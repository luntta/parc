//! The digests that bring work back into view: today, due, stale, review,
//! random, and the Inbox's waiting sources. The CLI prints them; any
//! frontend can ask for them. Each opens the index once and reads the vault's
//! own settings: the resurfacing limits in `config.yml`, and what each type's
//! statuses mean.

use std::collections::HashSet;
use std::path::Path;

use crate::config::load_config;
use crate::date;
use crate::error::ParcError;
use crate::index::{open_index, Connection};
use crate::schema::{load_schemas, SchemaRegistry, StatusCategory};
use crate::search::{
    search, CompareOp, DateFilter, Filter, HasCondition, SearchQuery, SearchResult, SortOrder,
};

/// Filters on status for a query already restricted to `type_name`.
pub fn open_work_filters(schemas: &SchemaRegistry, type_name: &str) -> Vec<Filter> {
    schemas
        .settled_statuses_for(type_name)
        .into_iter()
        .map(|status| Filter::Status {
            value: status,
            negated: true,
        })
        .collect()
}

/// Filters for fragments of `type_name` whose status its schema puts in
/// `category`: the type's other statuses are left out, and so are fragments
/// with no status. A type without such a status matches nothing.
pub fn status_category_filters(
    schemas: &SchemaRegistry,
    type_name: &str,
    category: StatusCategory,
) -> Vec<Filter> {
    let mut filters = vec![of_type(type_name), Filter::Has(HasCondition::Status)];
    if let Some(schema) = schemas.resolve(type_name) {
        filters.extend(
            schema
                .status_categories()
                .into_iter()
                .filter(|(_, c)| *c != category)
                .map(|(value, _)| Filter::Status {
                    value,
                    negated: true,
                }),
        );
    }
    filters
}

/// A digest's section: what it lists (at most the vault's limit), and how
/// many there were in all.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Section {
    pub results: Vec<SearchResult>,
    pub total: usize,
}

impl Section {
    fn capped(results: Vec<SearchResult>, limit: usize) -> Section {
        let total = results.len();
        Section {
            results: results.into_iter().take(limit).collect(),
            total,
        }
    }

    fn all(results: Vec<SearchResult>) -> Section {
        Section {
            total: results.len(),
            results,
        }
    }
}

/// What to look at today.
#[derive(Debug, Clone)]
pub struct Today {
    /// Created or updated today.
    pub touched: Section,
    /// Open todos due today or before.
    pub due: Section,
    /// Open todos of high priority or above.
    pub high_priority: Section,
}

pub fn today(vault: &Path) -> Result<Today, ParcError> {
    let limit = load_config(vault)?.resurfacing.today_section_limit;
    let schemas = load_schemas(vault)?;
    let conn = open_index(vault)?;
    let today = date::days_from_today(0);
    let on_today = |date: &str| DateFilter::Absolute {
        op: CompareOp::Eq,
        date: date.to_string(),
    };

    let created = run(
        &conn,
        vec![Filter::Created(on_today(&today))],
        SortOrder::UpdatedDesc,
        Some(limit),
    )?;
    let updated = run(
        &conn,
        vec![Filter::Updated(on_today(&today))],
        SortOrder::UpdatedDesc,
        Some(limit),
    )?;
    let touched = merge_unique([created, updated]);

    let mut due = vec![
        todo(),
        Filter::Due(DateFilter::Absolute {
            op: CompareOp::Lte,
            date: today,
        }),
    ];
    due.extend(open_work_filters(&schemas, "todo"));
    // Open or under way: whatever the todo type doesn't count as settled.
    let mut high = vec![
        todo(),
        Filter::Priority {
            op: CompareOp::Gte,
            value: "high".to_string(),
            negated: false,
        },
    ];
    high.extend(open_work_filters(&schemas, "todo"));

    Ok(Today {
        touched: Section::capped(touched, limit),
        due: Section::all(run(&conn, due, SortOrder::CreatedAsc, Some(limit))?),
        high_priority: Section::all(run(&conn, high, SortOrder::UpdatedDesc, Some(limit))?),
    })
}

/// Which open todos [`due`] lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueWhen {
    Today,
    Overdue,
    /// Due within the next seven days, or before.
    Soon,
}

impl std::str::FromStr for DueWhen {
    type Err = ParcError;

    fn from_str(s: &str) -> Result<DueWhen, ParcError> {
        match s {
            "today" => Ok(DueWhen::Today),
            "overdue" => Ok(DueWhen::Overdue),
            "this-week" | "soon" => Ok(DueWhen::Soon),
            other => Err(ParcError::ValidationError(format!(
                "unknown due bucket '{other}': expected today, overdue, or this-week"
            ))),
        }
    }
}

/// Open todos due `when`, oldest first.
pub fn due(vault: &Path, when: DueWhen) -> Result<Vec<SearchResult>, ParcError> {
    let schemas = load_schemas(vault)?;
    let conn = open_index(vault)?;
    let (op, date) = match when {
        DueWhen::Today => (CompareOp::Eq, date::days_from_today(0)),
        DueWhen::Overdue => (CompareOp::Lt, date::days_from_today(0)),
        DueWhen::Soon => (CompareOp::Lte, date::days_from_today(7)),
    };
    let mut filters = vec![todo(), Filter::Due(DateFilter::Absolute { op, date })];
    filters.extend(open_work_filters(&schemas, "todo"));
    run(&conn, filters, SortOrder::CreatedAsc, None)
}

/// The types [`stale`] looks at when none are named.
pub const STALE_TYPES: [&str; 3] = ["todo", "decision", "risk"];

/// Open work of `types` (or [`STALE_TYPES`]) untouched for `days` (or the
/// vault's `stale_days`), the longest untouched first.
pub fn stale(
    vault: &Path,
    days: Option<u64>,
    types: &[String],
    limit: Option<usize>,
) -> Result<Vec<SearchResult>, ParcError> {
    let days = days.unwrap_or(load_config(vault)?.resurfacing.stale_days);
    let cutoff = date::days_from_today(-i64::try_from(days).unwrap_or(i64::MAX));
    let schemas = load_schemas(vault)?;
    let conn = open_index(vault)?;
    let named: Vec<String> = if types.is_empty() {
        STALE_TYPES.iter().map(|t| t.to_string()).collect()
    } else {
        types.to_vec()
    };
    let mut groups = Vec::new();
    for type_name in named {
        let mut filters = vec![
            of_type(&type_name),
            Filter::Updated(DateFilter::Absolute {
                op: CompareOp::Lt,
                date: cutoff.clone(),
            }),
        ];
        filters.extend(open_work_filters(&schemas, &type_name));
        groups.push(run(&conn, filters, SortOrder::UpdatedAsc, limit)?);
    }
    let mut results = merge_unique(groups);
    results.sort_by(|a, b| a.updated_at.cmp(&b.updated_at));
    if let Some(limit) = limit {
        results.truncate(limit);
    }
    Ok(results)
}

/// What happened in a window of time, and what needs looking at.
#[derive(Debug, Clone)]
pub struct Review {
    pub edited: Vec<SearchResult>,
    pub created: Vec<SearchResult>,
    /// Decisions whose status the type counts as done, changed in the window.
    pub decisions_accepted: Vec<SearchResult>,
    pub risks_identified: Vec<SearchResult>,
    /// Open todos due within the next seven days, or before.
    pub due_soon: Vec<SearchResult>,
    /// Open todos untouched for the vault's `stale_days`.
    pub stale_todos: Vec<SearchResult>,
}

/// A review of `since` (a date shorthand such as `this-week`, or
/// `YYYY-MM-DD` and after; the vault's `review_window` if none).
pub fn review(vault: &Path, since: Option<&str>) -> Result<Review, ParcError> {
    let config = load_config(vault)?;
    let since = since.unwrap_or(&config.resurfacing.review_window);
    let window = match date::parse_relative_date(since) {
        Some(rel) => DateFilter::Relative(rel),
        None if date::parse_ymd(since).is_some() => DateFilter::Absolute {
            op: CompareOp::Gte,
            date: since.to_string(),
        },
        None => {
            return Err(ParcError::ParseError(format!(
                "invalid review window '{since}': expected a date shorthand or YYYY-MM-DD"
            )))
        }
    };
    let stale_cutoff =
        date::days_from_today(-i64::try_from(config.resurfacing.stale_days).unwrap_or(i64::MAX));
    let schemas = load_schemas(vault)?;
    let conn = open_index(vault)?;

    let mut decisions = status_category_filters(&schemas, "decision", StatusCategory::Done);
    decisions.push(Filter::Updated(window.clone()));
    let mut due_soon = vec![
        todo(),
        Filter::Due(DateFilter::Absolute {
            op: CompareOp::Lte,
            date: date::days_from_today(7),
        }),
    ];
    due_soon.extend(open_work_filters(&schemas, "todo"));
    let mut stale_todos = vec![
        todo(),
        Filter::Updated(DateFilter::Absolute {
            op: CompareOp::Lt,
            date: stale_cutoff,
        }),
    ];
    stale_todos.extend(open_work_filters(&schemas, "todo"));

    Ok(Review {
        edited: run(
            &conn,
            vec![Filter::Updated(window.clone())],
            SortOrder::UpdatedDesc,
            None,
        )?,
        created: run(
            &conn,
            vec![Filter::Created(window.clone())],
            SortOrder::CreatedDesc,
            None,
        )?,
        decisions_accepted: run(&conn, decisions, SortOrder::UpdatedDesc, None)?,
        risks_identified: run(
            &conn,
            vec![of_type("risk"), Filter::Created(window)],
            SortOrder::CreatedDesc,
            None,
        )?,
        due_soon: run(&conn, due_soon, SortOrder::CreatedAsc, None)?,
        stale_todos: run(&conn, stale_todos, SortOrder::UpdatedAsc, None)?,
    })
}

/// `count` fragments at random: of `type_name` (open work only, unless
/// `include_done`), or of any type but todos.
pub fn random(
    vault: &Path,
    type_name: Option<&str>,
    include_done: bool,
    count: usize,
) -> Result<Vec<SearchResult>, ParcError> {
    let schemas = load_schemas(vault)?;
    let conn = open_index(vault)?;
    let filters = match type_name {
        Some(type_name) => {
            let mut filters = vec![of_type(type_name)];
            if !include_done {
                filters.extend(open_work_filters(&schemas, type_name));
            }
            filters
        }
        None => vec![Filter::Type {
            value: "todo".to_string(),
            negated: true,
        }],
    };
    run(&conn, filters, SortOrder::Random, Some(count))
}

/// Sources not yet settled (waiting to be read, or being read), the most
/// recently changed first: what the Inbox lists.
pub fn inbox(vault: &Path) -> Result<Vec<SearchResult>, ParcError> {
    let schemas = load_schemas(vault)?;
    let conn = open_index(vault)?;
    let mut filters = vec![of_type("source")];
    filters.extend(open_work_filters(&schemas, "source"));
    run(&conn, filters, SortOrder::UpdatedDesc, None)
}

fn run(
    conn: &Connection,
    filters: Vec<Filter>,
    sort: SortOrder,
    limit: Option<usize>,
) -> Result<Vec<SearchResult>, ParcError> {
    search(
        conn,
        &SearchQuery {
            text_terms: Vec::new(),
            filters,
            sort,
            limit,
        },
    )
}

fn of_type(type_name: &str) -> Filter {
    Filter::Type {
        value: type_name.to_string(),
        negated: false,
    }
}

fn todo() -> Filter {
    of_type("todo")
}

/// The results of `groups` in order, each fragment once.
fn merge_unique(groups: impl IntoIterator<Item = Vec<SearchResult>>) -> Vec<SearchResult> {
    let mut seen = HashSet::new();
    groups
        .into_iter()
        .flatten()
        .filter(|r| seen.insert(r.id.clone()))
        .collect()
}
