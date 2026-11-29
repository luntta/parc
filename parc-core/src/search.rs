use std::collections::BTreeMap;

use rusqlite::Connection;

use crate::date::{self, RelativeDate};
use crate::error::ParcError;

// ── AST types ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextTerm {
    Word(String),
    Phrase(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Lt,
    Gt,
    Lte,
    Gte,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DateFilter {
    Relative(RelativeDate),
    RelativeWithOp { op: CompareOp, rel: RelativeDate },
    Absolute { op: CompareOp, date: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HasCondition {
    Attachments,
    Links,
    Due,
    Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InScope {
    Files,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    Type {
        value: String,
        negated: bool,
    },
    Status {
        value: String,
        negated: bool,
    },
    Priority {
        op: CompareOp,
        value: String,
        negated: bool,
    },
    Tag {
        value: String,
        negated: bool,
    },
    Due(DateFilter),
    Created(DateFilter),
    Updated(DateFilter),
    CreatedBy {
        value: String,
        negated: bool,
    },
    Has(HasCondition),
    Linked(String),
    Is(IsCondition),
    In(InScope),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsCondition {
    Archived,
    All,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortOrder {
    #[default]
    UpdatedDesc,
    UpdatedAsc,
    CreatedDesc,
    CreatedAsc,
    Random,
    /// Order by fuzzy match score (highest first). Falls back to UpdatedDesc
    /// for SQL pre-fetch — the actual scoring is applied after nucleo runs.
    Score,
}

#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    pub text_terms: Vec<TextTerm>,
    pub filters: Vec<Filter>,
    pub sort: SortOrder,
    pub limit: Option<usize>,
}

/// A matching passage inside an attachment when searching with `in:files`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileHit {
    pub filename: String,
    pub part: usize,
    pub label: String,
    pub snippet: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SearchResult {
    pub id: String,
    pub fragment_type: String,
    pub title: String,
    pub status: Option<String>,
    pub tags: Vec<String>,
    pub updated_at: String,
    pub created_at: String,
    pub snippet: Option<String>,
    /// Serialized only when true: fuzzy hits don't carry it, so absent means "not known to be archived".
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// The type's other frontmatter fields (priority, due, likelihood, …), as indexed. `status` and
    /// `archived` have their own members and are left out. Fuzzy hits don't carry them.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, serde_json::Value>,
    /// Matching attachment parts when searching with `in:files`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_hits: Vec<FileHit>,
}

/// Whether the query explicitly searches inside attachment text (`in:files`).
pub fn has_in_files(query: &SearchQuery) -> bool {
    query
        .filters
        .iter()
        .any(|f| matches!(f, Filter::In(InScope::Files)))
}

// ── Parser ─────────────────────────────────────────────────────────────

const FILTER_FIELDS: &[&str] = &[
    "type", "status", "priority", "tag", "due", "created", "updated", "by", "has", "linked", "is",
    "in",
];

/// Parse a DSL query string into a SearchQuery AST.
pub fn parse_query(input: &str) -> Result<SearchQuery, ParcError> {
    let mut text_terms = Vec::new();
    let mut filters = Vec::new();

    let input = input.trim();
    if input.is_empty() {
        return Ok(SearchQuery::default());
    }

    let mut chars = input.chars().peekable();

    while chars.peek().is_some() {
        // Skip whitespace
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }

        // Quoted phrase
        if chars.peek() == Some(&'"') {
            chars.next(); // consume opening quote
            let mut phrase = String::new();
            while let Some(&c) = chars.peek() {
                if c == '"' {
                    chars.next(); // consume closing quote
                    break;
                }
                phrase.push(c);
                chars.next();
            }
            if !phrase.is_empty() {
                text_terms.push(TextTerm::Phrase(phrase));
            }
            continue;
        }

        // Hashtag shorthand for tag filter
        if chars.peek() == Some(&'#') {
            chars.next(); // consume #
            let word = consume_word(&mut chars);
            if !word.is_empty() {
                filters.push(Filter::Tag {
                    value: word.to_lowercase(),
                    negated: false,
                });
            }
            continue;
        }

        // Consume a word/token
        let token = consume_word(&mut chars);
        if token.is_empty() {
            continue;
        }

        // Check if it's a filter: field:value
        if let Some(colon_pos) = token.find(':') {
            let field = &token[..colon_pos];
            let value = &token[colon_pos + 1..];

            if FILTER_FIELDS.contains(&field) && !value.is_empty() {
                {
                    let f = parse_filter(field, value)?;
                    filters.push(f);
                    continue;
                }
            }
        }

        // Plain text word
        text_terms.push(TextTerm::Word(token));
    }

    Ok(SearchQuery {
        text_terms,
        filters,
        sort: SortOrder::default(),
        limit: None,
    })
}

fn consume_word(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut word = String::new();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            break;
        }
        word.push(c);
        chars.next();
    }
    word
}

fn parse_filter(field: &str, value: &str) -> Result<Filter, ParcError> {
    match field {
        "type" => {
            let (negated, val) = parse_negation(value);
            Ok(Filter::Type {
                value: val.to_string(),
                negated,
            })
        }
        "status" => {
            let (negated, val) = parse_negation(value);
            Ok(Filter::Status {
                value: val.to_string(),
                negated,
            })
        }
        "priority" => {
            let (op, negated, val) = parse_compare_value(value);
            Ok(Filter::Priority {
                op,
                value: val.to_string(),
                negated,
            })
        }
        "tag" => {
            let (negated, val) = parse_negation(value);
            Ok(Filter::Tag {
                value: val.to_lowercase(),
                negated,
            })
        }
        "due" => Ok(Filter::Due(parse_date_filter(value)?)),
        "created" => Ok(Filter::Created(parse_date_filter(value)?)),
        "updated" => Ok(Filter::Updated(parse_date_filter(value)?)),
        "by" => {
            let (negated, val) = parse_negation(value);
            Ok(Filter::CreatedBy {
                value: val.to_string(),
                negated,
            })
        }
        "has" => match value {
            "attachments" => Ok(Filter::Has(HasCondition::Attachments)),
            "links" => Ok(Filter::Has(HasCondition::Links)),
            "due" => Ok(Filter::Has(HasCondition::Due)),
            "status" => Ok(Filter::Has(HasCondition::Status)),
            _ => Err(ParcError::ParseError(format!(
                "unknown has: condition '{}'",
                value
            ))),
        },
        "linked" => Ok(Filter::Linked(value.to_string())),
        "is" => match value {
            "archived" => Ok(Filter::Is(IsCondition::Archived)),
            "all" => Ok(Filter::Is(IsCondition::All)),
            _ => Err(ParcError::ParseError(format!(
                "unknown is: condition '{}'",
                value
            ))),
        },
        "in" => match value {
            "files" => Ok(Filter::In(InScope::Files)),
            _ => Err(ParcError::ParseError(format!(
                "unknown in: scope '{}'",
                value
            ))),
        },
        _ => Err(ParcError::ParseError(format!(
            "unknown filter field '{}'",
            field
        ))),
    }
}

fn parse_negation(value: &str) -> (bool, &str) {
    if let Some(rest) = value.strip_prefix('!') {
        (true, rest)
    } else {
        (false, value)
    }
}

fn parse_compare_value(value: &str) -> (CompareOp, bool, &str) {
    let (negated, value) = parse_negation(value);
    if let Some(rest) = value.strip_prefix(">=") {
        (CompareOp::Gte, negated, rest)
    } else if let Some(rest) = value.strip_prefix("<=") {
        (CompareOp::Lte, negated, rest)
    } else if let Some(rest) = value.strip_prefix('>') {
        (CompareOp::Gt, negated, rest)
    } else if let Some(rest) = value.strip_prefix('<') {
        (CompareOp::Lt, negated, rest)
    } else {
        (CompareOp::Eq, negated, value)
    }
}

fn parse_date_filter(value: &str) -> Result<DateFilter, ParcError> {
    // Check for comparison operators first
    let (op, val) = if let Some(rest) = value.strip_prefix(">=") {
        (CompareOp::Gte, rest)
    } else if let Some(rest) = value.strip_prefix("<=") {
        (CompareOp::Lte, rest)
    } else if let Some(rest) = value.strip_prefix('>') {
        (CompareOp::Gt, rest)
    } else if let Some(rest) = value.strip_prefix('<') {
        (CompareOp::Lt, rest)
    } else {
        // Could be a relative date or an exact date (implicit Eq)
        if let Some(rel) = parse_relative_date(value) {
            return Ok(DateFilter::Relative(rel));
        }
        // Try as absolute date
        validate_date(value)?;
        return Ok(DateFilter::Absolute {
            op: CompareOp::Eq,
            date: value.to_string(),
        });
    };

    // After operator: could be relative or absolute
    if let Some(rel) = parse_relative_date(val) {
        return Ok(DateFilter::RelativeWithOp { op, rel });
    }
    validate_date(val)?;
    Ok(DateFilter::Absolute {
        op,
        date: val.to_string(),
    })
}

fn parse_relative_date(value: &str) -> Option<RelativeDate> {
    date::parse_relative_date(value)
}

fn validate_date(value: &str) -> Result<(), ParcError> {
    date::parse_ymd(value).map(|_| ()).ok_or_else(|| {
        ParcError::ParseError(format!("invalid date '{}': expected YYYY-MM-DD", value))
    })
}

// ── Date resolution ────────────────────────────────────────────────────

fn resolve_relative_date(rel: &RelativeDate) -> (String, String) {
    date::resolve_relative_date_to_range(rel)
}

// ── SQL Compiler ───────────────────────────────────────────────────────

const PRIORITY_ORDER: &[&str] = &["none", "low", "medium", "high", "critical"];

fn priority_rank(p: &str) -> Option<usize> {
    PRIORITY_ORDER.iter().position(|&x| x == p)
}

fn priorities_for_op(op: CompareOp, value: &str) -> Option<Vec<String>> {
    let rank = priority_rank(value)?;
    let selected: Vec<String> = match op {
        CompareOp::Eq => vec![value.to_string()],
        CompareOp::Gt => PRIORITY_ORDER[rank + 1..]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        CompareOp::Gte => PRIORITY_ORDER[rank..]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        CompareOp::Lt => PRIORITY_ORDER[..rank]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        CompareOp::Lte => PRIORITY_ORDER[..=rank]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };
    Some(selected)
}

struct CompiledQuery {
    sql: String,
    params: Vec<Box<dyn rusqlite::types::ToSql>>,
}

/// WHERE conditions for a query's filters, with their parameters.
#[derive(Default)]
struct FilterClauses {
    conditions: Vec<String>,
    params: Vec<Box<dyn rusqlite::types::ToSql>>,
    has_is_filter: bool,
}

impl FilterClauses {
    /// Adds a parameter and returns its number for `?N`.
    fn param(
        &mut self,
        param_idx: &mut usize,
        value: impl rusqlite::types::ToSql + 'static,
    ) -> usize {
        self.params.push(Box::new(value));
        *param_idx += 1;
        *param_idx - 1
    }
}

/// `value` with SQL `LIKE` wildcards escaped, for a pattern with `ESCAPE '\'`.
fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Adds a condition for each filter, numbering parameters from `*param_idx`.
///
/// Negated filters keep rows whose column is NULL, so `status:!done` includes a
/// note with no status: in SQL `NULL != 'done'` is NULL, which would drop it.
/// Tag filters are subqueries rather than joins, so a full-text query keeps its
/// `snippet()` alongside them.
fn apply_filters(
    filters: &[Filter],
    clauses: &mut FilterClauses,
    param_idx: &mut usize,
) -> Result<(), ParcError> {
    for filter in filters {
        let condition = match filter {
            Filter::Type { value, negated } => {
                let p = clauses.param(param_idx, value.clone());
                format!("f.type {} ?{p}", if *negated { "!=" } else { "=" })
            }
            Filter::Status { value, negated } => {
                let p = clauses.param(param_idx, value.clone());
                format!("f.status {} ?{p}", if *negated { "IS NOT" } else { "=" })
            }
            Filter::Priority { op, value, negated } => {
                let priorities = priorities_for_op(*op, value).ok_or_else(|| {
                    ParcError::ParseError(format!("unknown priority '{}'", value))
                })?;
                if priorities.is_empty() {
                    // Nothing is above critical or below none, so `!>critical` is everything.
                    if *negated { "1=1" } else { "1=0" }.to_string()
                } else {
                    let placeholders: Vec<String> = priorities
                        .into_iter()
                        .map(|p| format!("?{}", clauses.param(param_idx, p)))
                        .collect();
                    let placeholders = placeholders.join(", ");
                    if *negated {
                        format!("(f.priority IS NULL OR f.priority NOT IN ({placeholders}))")
                    } else {
                        format!("f.priority IN ({placeholders})")
                    }
                }
            }
            Filter::Tag { value, negated } => {
                let p = clauses.param(param_idx, value.clone());
                format!(
                    "f.id {}IN (SELECT fragment_id FROM fragment_tags WHERE tag = ?{p})",
                    if *negated { "NOT " } else { "" }
                )
            }
            Filter::Due(df) => date_condition("f.due", df, clauses, param_idx),
            Filter::Created(df) => {
                date_condition("date(f.created_at, 'localtime')", df, clauses, param_idx)
            }
            Filter::Updated(df) => {
                date_condition("date(f.updated_at, 'localtime')", df, clauses, param_idx)
            }
            Filter::CreatedBy { value, negated } => {
                let p = clauses.param(param_idx, value.clone());
                format!(
                    "f.created_by {} ?{p}",
                    if *negated { "IS NOT" } else { "=" }
                )
            }
            // A link that names no fragment, several, or only its source has no resolved_id.
            Filter::Has(HasCondition::Links) => "EXISTS (SELECT 1 FROM fragment_links \
                 WHERE source_id = f.id AND resolved_id IS NOT NULL)"
                .to_string(),
            Filter::Has(HasCondition::Due) => "f.due IS NOT NULL".to_string(),
            Filter::Has(HasCondition::Status) => "f.status IS NOT NULL".to_string(),
            Filter::Has(HasCondition::Attachments) => "f.attachment_count > 0".to_string(),
            Filter::Is(IsCondition::Archived) => {
                clauses.has_is_filter = true;
                "f.archived = 1".to_string()
            }
            Filter::Is(IsCondition::All) => {
                clauses.has_is_filter = true;
                continue;
            }
            // Fragments with indexed attachment text; words in the query are
            // matched against that text by the caller.
            Filter::In(InScope::Files) => "EXISTS (SELECT 1 FROM attachment_files \
                 WHERE fragment_id = f.id AND status = 'ready')"
                .to_string(),
            Filter::Linked(id_prefix) => {
                let pattern = format!("{}%", escape_like(&id_prefix.to_uppercase()));
                let p = clauses.param(param_idx, pattern);
                // Through resolved_id: a frontmatter link may be stored as a short prefix.
                format!(
                    "EXISTS (SELECT 1 FROM fragment_links WHERE \
                     (source_id = f.id AND resolved_id LIKE ?{p} ESCAPE '\\') OR \
                     (resolved_id = f.id AND source_id LIKE ?{p} ESCAPE '\\'))"
                )
            }
        };
        clauses.conditions.push(condition);
    }
    Ok(())
}

fn build_filter_clauses(
    filters: &[Filter],
    start_param_idx: usize,
) -> Result<FilterClauses, ParcError> {
    let mut clauses = FilterClauses::default();
    let mut param_idx = start_param_idx;
    apply_filters(filters, &mut clauses, &mut param_idx)?;
    Ok(clauses)
}

/// Words matched against attachment text, for `in:files` with words.
fn attachment_match_condition(
    clauses: &mut FilterClauses,
    param_idx: &mut usize,
    terms: &[TextTerm],
) {
    let p = clauses.param(param_idx, build_fts_expression(terms));
    // Not correlated: the match runs once, not once per fragment.
    clauses.conditions.push(format!(
        "f.id IN (SELECT fragment_id FROM attachment_fts WHERE attachment_fts MATCH ?{p})"
    ));
}

fn compile_query(query: &SearchQuery) -> Result<CompiledQuery, ParcError> {
    let mut clauses = FilterClauses::default();
    let mut param_idx: usize = 1;
    let use_fts = !query.text_terms.is_empty();

    const COLUMNS: &str = "f.id, f.type, f.title, f.status, f.updated_at";
    // Tags come with the row, as a JSON array (column 9): one query, not one
    // more per result.
    const MORE_COLUMNS: &str = "f.archived, f.created_at, f.extra_json, \
         (SELECT json_group_array(tag) FROM \
           (SELECT tag FROM fragment_tags WHERE fragment_id = f.id ORDER BY tag)) AS tags";
    let mut sql = if use_fts && has_in_files(query) {
        attachment_match_condition(&mut clauses, &mut param_idx, &query.text_terms);
        format!("SELECT {COLUMNS}, NULL as snippet, {MORE_COLUMNS} FROM fragments f")
    } else if use_fts {
        let p = clauses.param(&mut param_idx, build_fts_expression(&query.text_terms));
        clauses.conditions.push(format!("fragments_fts MATCH ?{p}"));
        format!(
            "SELECT {COLUMNS}, snippet(fragments_fts, 2, '»', '«', '…', 20) as snippet, {MORE_COLUMNS} \
             FROM fragments f JOIN fragments_fts ON fragments_fts.id = f.id"
        )
    } else {
        format!("SELECT {COLUMNS}, NULL as snippet, {MORE_COLUMNS} FROM fragments f")
    };

    apply_filters(&query.filters, &mut clauses, &mut param_idx)?;

    // By default, exclude archived fragments unless is:archived or is:all is specified
    if !clauses.has_is_filter {
        clauses.conditions.push("f.archived = 0".to_string());
    }

    if !clauses.conditions.is_empty() {
        sql += " WHERE ";
        sql += &clauses.conditions.join(" AND ");
    }

    sql += &format!(" ORDER BY {}", sql_order_clause(query.sort));

    if let Some(limit) = query.limit {
        sql += &format!(" LIMIT {}", limit);
    }

    Ok(CompiledQuery {
        sql,
        params: clauses.params,
    })
}

fn sql_order_clause(sort: SortOrder) -> &'static str {
    match sort {
        // Score is applied post-fetch by the fuzzy matcher; pre-sort by
        // updated_at so empty-pattern fuzzy queries land in a sensible order.
        SortOrder::UpdatedDesc | SortOrder::Score => "f.updated_at DESC",
        SortOrder::UpdatedAsc => "f.updated_at ASC",
        SortOrder::CreatedDesc => "f.created_at DESC",
        SortOrder::CreatedAsc => "f.created_at ASC",
        SortOrder::Random => "RANDOM()",
    }
}

/// Words go to FTS5 as barewords only when they are plain words (letters, digits, `_`,
/// optionally ending in `*` for a prefix search). Anything else, such as `half-baked`,
/// `parc_core::ops` or a half-typed `status:`, is quoted, so FTS5 reads it as text
/// rather than as query syntax and fails or matches a column.
fn build_fts_expression(terms: &[TextTerm]) -> String {
    let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let parts: Vec<String> = terms
        .iter()
        .map(|t| match t {
            TextTerm::Word(w) => {
                let stem = w.strip_suffix('*').unwrap_or(w);
                let bare = !stem.is_empty()
                    && stem
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || !c.is_ascii());
                if bare && !matches!(stem, "AND" | "OR" | "NOT" | "NEAR") {
                    w.clone()
                } else {
                    quote(w)
                }
            }
            TextTerm::Phrase(p) => quote(p),
        })
        .collect();
    parts.join(" ")
}

/// The condition for a date filter. A relative date is a range of days (one
/// day for `today`, Monday to Sunday for `this-week`): `=` is inside it, `<` is
/// before its first day, `<=` is up to its last, `>` after its last, and `>=`
/// from its first.
fn date_condition(
    column: &str,
    df: &DateFilter,
    clauses: &mut FilterClauses,
    param_idx: &mut usize,
) -> String {
    let sql_op = |op: &CompareOp| match op {
        CompareOp::Eq => "=",
        CompareOp::Lt => "<",
        CompareOp::Gt => ">",
        CompareOp::Lte => "<=",
        CompareOp::Gte => ">=",
    };
    let (op, start, end) = match df {
        DateFilter::Absolute { op, date } => {
            let p = clauses.param(param_idx, date.clone());
            return format!("{column} {} ?{p}", sql_op(op));
        }
        DateFilter::Relative(rel) => {
            let (start, end) = resolve_relative_date(rel);
            (CompareOp::Eq, start, end)
        }
        DateFilter::RelativeWithOp { op, rel } => {
            let (start, end) = resolve_relative_date(rel);
            (*op, start, end)
        }
    };
    match op {
        CompareOp::Eq if start == end => {
            let p = clauses.param(param_idx, start);
            format!("{column} = ?{p}")
        }
        CompareOp::Eq => {
            let p1 = clauses.param(param_idx, start);
            let p2 = clauses.param(param_idx, end);
            format!("{column} >= ?{p1} AND {column} <= ?{p2}")
        }
        CompareOp::Lt | CompareOp::Gte => {
            let p = clauses.param(param_idx, start);
            format!("{column} {} ?{p}", sql_op(&op))
        }
        CompareOp::Lte | CompareOp::Gt => {
            let p = clauses.param(param_idx, end);
            format!("{column} {} ?{p}", sql_op(&op))
        }
    }
}

// ── Public search function ─────────────────────────────────────────────

/// A row's `extra_json` as the fields a result carries: everything but what `SearchResult` has members for.
fn indexed_fields(extra_json: Option<String>) -> BTreeMap<String, serde_json::Value> {
    let mut fields: BTreeMap<String, serde_json::Value> = extra_json
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    fields.remove("status");
    fields.remove("archived");
    fields
}

/// Execute a search query against the index.
pub fn search(conn: &Connection, query: &SearchQuery) -> Result<Vec<SearchResult>, ParcError> {
    let compiled = compile_query(query)?;
    let in_files = has_in_files(query);
    let fts_expr = if in_files && !query.text_terms.is_empty() {
        Some(build_fts_expression(&query.text_terms))
    } else {
        None
    };

    let params_refs: Vec<&dyn rusqlite::types::ToSql> =
        compiled.params.iter().map(|p| p.as_ref()).collect();
    let mut stmt = conn.prepare(&compiled.sql)?;
    let rows = stmt.query_map(params_refs.as_slice(), |row| {
        Ok(SearchResult {
            id: row.get(0)?,
            fragment_type: row.get(1)?,
            title: row.get(2)?,
            status: row.get(3)?,
            tags: tags_column(row.get(9)?),
            updated_at: row.get(4)?,
            created_at: row.get(7)?,
            snippet: row.get(5)?,
            archived: row.get::<_, i64>(6)? != 0,
            fields: indexed_fields(row.get(8)?),
            file_hits: Vec::new(),
        })
    })?;

    let mut results = rows.collect::<Result<Vec<_>, _>>()?;
    if let Some(ref expr) = fts_expr {
        let mut hits = query_file_hits(conn, expr)?;
        for result in &mut results {
            result.file_hits = hits.remove(&result.id).unwrap_or_default();
        }
    }
    Ok(results)
}

/// The tags subquery's JSON array.
fn tags_column(json: Option<String>) -> Vec<String> {
    json.and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

/// The best three matching attachment parts of each fragment. One full-text
/// query ranks every matching part (rather than one query per result, each of
/// which ran the match over every part of every attachment); the snippet and
/// text are then read only for the parts kept.
fn query_file_hits(
    conn: &Connection,
    fts_expr: &str,
) -> Result<std::collections::HashMap<String, Vec<FileHit>>, ParcError> {
    let mut ranked = conn.prepare_cached(
        "SELECT rowid, fragment_id FROM attachment_fts
         WHERE attachment_fts MATCH ?1 ORDER BY bm25(attachment_fts)",
    )?;
    let mut kept: std::collections::HashMap<String, Vec<i64>> = Default::default();
    let mut rows = ranked.query([fts_expr])?;
    while let Some(row) = rows.next()? {
        let these = kept.entry(row.get(1)?).or_default();
        if these.len() < 3 {
            these.push(row.get(0)?);
        }
    }
    let mut part = conn.prepare_cached(
        "SELECT a.filename, CAST(a.part AS INTEGER), a.text,
                snippet(attachment_fts, 3, '»', '«', '…', 20), af.unit
         FROM attachment_fts a
         LEFT JOIN attachment_files af ON af.fragment_id = a.fragment_id AND af.filename = a.filename
         WHERE attachment_fts MATCH ?1 AND a.rowid = ?2",
    )?;
    let mut hits = std::collections::HashMap::with_capacity(kept.len());
    for (fragment_id, rowids) in kept {
        let mut these = Vec::with_capacity(rowids.len());
        for rowid in rowids {
            let hit = part.query_row(rusqlite::params![fts_expr, rowid], |row| {
                let part = row.get::<_, i64>(1)?.max(1) as usize;
                let text: String = row.get(2)?;
                let unit = row
                    .get::<_, Option<String>>(4)?
                    .as_deref()
                    .and_then(crate::extract::PartUnit::parse)
                    .unwrap_or(crate::extract::PartUnit::Page);
                Ok(FileHit {
                    filename: row.get(0)?,
                    part,
                    label: unit.format_ref(part, Some(&text)),
                    snippet: row.get(3)?,
                })
            })?;
            these.push(hit);
        }
        hits.insert(fragment_id, these);
    }
    Ok(hits)
}

// ── Fuzzy search ───────────────────────────────────────────────────────

/// Execute a fuzzy search. Structured filters are applied via SQL; bare
/// text terms are joined into a fuzzy pattern run by [`crate::fuzzy`]; quoted
/// phrases survive as required substrings (case-insensitive) over title or
/// body. With `in:files`, the words are matched against attachment text in SQL
/// instead, as [`search`] does, and every candidate is a hit.
pub fn fuzzy_search(
    conn: &Connection,
    query: &SearchQuery,
) -> Result<Vec<crate::fuzzy::FuzzyHit>, ParcError> {
    let candidates = load_fuzzy_candidates(conn, query)?;
    let in_files = has_in_files(query);

    let pattern: String = query
        .text_terms
        .iter()
        .filter(|_| !in_files)
        .filter_map(|t| match t {
            TextTerm::Word(w) => Some(w.as_str()),
            TextTerm::Phrase(_) => None,
        })
        .collect::<Vec<_>>()
        .join(" ");

    let phrases: Vec<String> = query
        .text_terms
        .iter()
        .filter(|_| !in_files)
        .filter_map(|t| match t {
            TextTerm::Phrase(p) => Some(p.to_lowercase()),
            TextTerm::Word(_) => None,
        })
        .collect();

    let mut engine = crate::fuzzy::FuzzyEngine::new();
    engine.set_candidates(candidates);
    engine.set_pattern(&pattern);
    engine.poll_until_done();

    let mut hits = engine.hits(usize::MAX);

    if !phrases.is_empty() {
        hits.retain(|h| {
            let title_lc = h.item.title.to_lowercase();
            let body_lc = h.item.body.to_lowercase();
            phrases
                .iter()
                .all(|p| title_lc.contains(p) || body_lc.contains(p))
        });
    }

    // For non-empty patterns the snapshot is in score order. If the user
    // requested an explicit non-Score sort, re-sort the surviving hits.
    if !pattern.is_empty() {
        match query.sort {
            SortOrder::Score | SortOrder::UpdatedDesc => {
                if matches!(query.sort, SortOrder::UpdatedDesc) {
                    hits.sort_by(|a, b| b.item.updated_at.cmp(&a.item.updated_at));
                }
            }
            SortOrder::UpdatedAsc => hits.sort_by(|a, b| a.item.updated_at.cmp(&b.item.updated_at)),
            SortOrder::CreatedDesc => {
                hits.sort_by(|a, b| b.item.created_at.cmp(&a.item.created_at))
            }
            SortOrder::CreatedAsc => hits.sort_by(|a, b| a.item.created_at.cmp(&b.item.created_at)),
            SortOrder::Random => {
                // Deterministic-enough shuffle without pulling in `rand`:
                // rotate by a value derived from the pattern length.
                let n = hits.len();
                if n > 1 {
                    let shift = pattern.len() % n;
                    hits.rotate_left(shift);
                }
            }
        }
    }
    // For empty pattern, the snapshot preserves SQL insertion order, which
    // already matches the requested sort (see `sql_order_clause`). Nothing to do.

    if let Some(limit) = query.limit {
        hits.truncate(limit);
    }

    Ok(hits)
}

/// Load candidate fragments for fuzzy matching after applying structured
/// filters in SQL. Bare text terms are ignored here, and callers pass them to
/// [`crate::fuzzy::FuzzyEngine`], except with `in:files`, where they are
/// matched against attachment text here.
pub fn load_fuzzy_candidates(
    conn: &Connection,
    query: &SearchQuery,
) -> Result<Vec<crate::fuzzy::FuzzyItem>, ParcError> {
    let mut clauses = build_filter_clauses(&query.filters, 1)?;
    if has_in_files(query) && !query.text_terms.is_empty() {
        let mut param_idx = clauses.params.len() + 1;
        attachment_match_condition(&mut clauses, &mut param_idx, &query.text_terms);
    }

    let mut sql = String::from(
        "SELECT f.id, f.type, f.title, f.status, f.priority, f.due, f.assignee, f.body, f.created_at, f.updated_at, \
         (SELECT json_group_array(tag) FROM \
           (SELECT tag FROM fragment_tags WHERE fragment_id = f.id ORDER BY tag)) \
         FROM fragments f",
    );

    let mut all_conditions = clauses.conditions;
    if !clauses.has_is_filter {
        all_conditions.push("f.archived = 0".to_string());
    }
    if !all_conditions.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&all_conditions.join(" AND "));
    }
    sql.push_str(&format!(" ORDER BY {}", sql_order_clause(query.sort)));

    let params_refs: Vec<&dyn rusqlite::types::ToSql> =
        clauses.params.iter().map(|p| p.as_ref()).collect();
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_refs.as_slice(), |row| {
        Ok(crate::fuzzy::FuzzyItem {
            id: row.get(0)?,
            fragment_type: row.get(1)?,
            title: row.get(2)?,
            status: row.get(3)?,
            priority: row.get(4)?,
            due: row.get(5)?,
            assignee: row.get(6)?,
            body: row.get(7)?,
            created_at: row.get(8)?,
            updated_at: row.get(9)?,
            tags: tags_column(row.get(10)?),
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fragment::{self, Fragment};
    use crate::index;
    use chrono::{NaiveDate, Utc};
    use std::collections::BTreeMap;

    fn setup_test_vault() -> (tempfile::TempDir, Connection) {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();
        let conn = index::init_index(&vault).unwrap();
        (tmp, conn)
    }

    fn make_todo(title: &str, status: &str, tags: Vec<String>) -> Fragment {
        let mut extra = BTreeMap::new();
        extra.insert(
            "status".to_string(),
            serde_json::Value::String(status.to_string()),
        );
        Fragment {
            id: fragment::new_id(),
            fragment_type: "todo".to_string(),
            title: title.to_string(),
            tags: tags.clone(),
            links: Vec::new(),
            attachments: Vec::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            created_by: None,
            extra_fields: extra,
            body: format!("Body of {}", title),
        }
    }

    fn make_fragment_with(
        title: &str,
        ftype: &str,
        status: Option<&str>,
        priority: Option<&str>,
        due: Option<&str>,
        tags: Vec<String>,
        body: &str,
    ) -> Fragment {
        let mut extra = BTreeMap::new();
        if let Some(s) = status {
            extra.insert(
                "status".to_string(),
                serde_json::Value::String(s.to_string()),
            );
        }
        if let Some(p) = priority {
            extra.insert(
                "priority".to_string(),
                serde_json::Value::String(p.to_string()),
            );
        }
        if let Some(d) = due {
            extra.insert("due".to_string(), serde_json::Value::String(d.to_string()));
        }
        Fragment {
            id: fragment::new_id(),
            fragment_type: ftype.to_string(),
            title: title.to_string(),
            tags: tags.clone(),
            links: Vec::new(),
            attachments: Vec::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            created_by: None,
            extra_fields: extra,
            body: body.to_string(),
        }
    }

    // ── Parser unit tests ──────────────────────────────────────────────

    #[test]
    fn test_parse_empty() {
        let q = parse_query("").unwrap();
        assert!(q.text_terms.is_empty());
        assert!(q.filters.is_empty());
    }

    #[test]
    fn test_parse_simple_word() {
        let q = parse_query("hello").unwrap();
        assert_eq!(q.text_terms, vec![TextTerm::Word("hello".to_string())]);
        assert!(q.filters.is_empty());
    }

    #[test]
    fn test_parse_multiple_words() {
        let q = parse_query("hello world").unwrap();
        assert_eq!(q.text_terms.len(), 2);
        assert_eq!(q.text_terms[0], TextTerm::Word("hello".to_string()));
        assert_eq!(q.text_terms[1], TextTerm::Word("world".to_string()));
    }

    #[test]
    fn test_parse_phrase() {
        let q = parse_query("\"exact match\"").unwrap();
        assert_eq!(
            q.text_terms,
            vec![TextTerm::Phrase("exact match".to_string())]
        );
    }

    #[test]
    fn test_parse_type_filter() {
        let q = parse_query("type:todo").unwrap();
        assert!(q.text_terms.is_empty());
        assert_eq!(
            q.filters,
            vec![Filter::Type {
                value: "todo".to_string(),
                negated: false
            }]
        );
    }

    #[test]
    fn test_parse_status_negation() {
        let q = parse_query("status:!done").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Status {
                value: "done".to_string(),
                negated: true
            }]
        );
    }

    #[test]
    fn test_parse_hashtag() {
        let q = parse_query("#backend").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Tag {
                value: "backend".to_string(),
                negated: false
            }]
        );
    }

    #[test]
    fn test_parse_tag_filter() {
        let q = parse_query("tag:frontend").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Tag {
                value: "frontend".to_string(),
                negated: false
            }]
        );
    }

    #[test]
    fn test_parse_date_shorthand_today() {
        let q = parse_query("due:today").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Due(DateFilter::Relative(RelativeDate::Today))]
        );
    }

    #[test]
    fn test_parse_date_shorthand_this_week() {
        let q = parse_query("due:this-week").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Due(DateFilter::Relative(RelativeDate::ThisWeek))]
        );
    }

    #[test]
    fn test_parse_date_overdue() {
        let q = parse_query("due:overdue").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Due(DateFilter::Relative(RelativeDate::Overdue))]
        );
    }

    #[test]
    fn test_parse_date_days_ago() {
        let q = parse_query("created:30-days-ago").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Created(DateFilter::Relative(
                RelativeDate::DaysAgo(30)
            ))]
        );
    }

    #[test]
    fn test_parse_date_comparison() {
        let q = parse_query("created:>2026-01-01").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Created(DateFilter::Absolute {
                op: CompareOp::Gt,
                date: "2026-01-01".to_string(),
            })]
        );
    }

    #[test]
    fn test_parse_relative_date_comparison() {
        let q = parse_query("due:<=today").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Due(DateFilter::RelativeWithOp {
                op: CompareOp::Lte,
                rel: RelativeDate::Today,
            })]
        );
    }

    #[test]
    fn test_timestamp_date_filters_use_local_date() {
        let q = SearchQuery {
            text_terms: Vec::new(),
            filters: vec![
                Filter::Created(DateFilter::Absolute {
                    op: CompareOp::Eq,
                    date: "2026-04-27".to_string(),
                }),
                Filter::Updated(DateFilter::Absolute {
                    op: CompareOp::Eq,
                    date: "2026-04-27".to_string(),
                }),
            ],
            sort: SortOrder::UpdatedDesc,
            limit: None,
        };

        let compiled = compile_query(&q).unwrap();

        assert!(compiled
            .sql
            .contains("date(f.created_at, 'localtime') = ?1"));
        assert!(compiled
            .sql
            .contains("date(f.updated_at, 'localtime') = ?2"));
        assert!(!compiled.sql.contains("substr(f.created_at"));
        assert!(!compiled.sql.contains("substr(f.updated_at"));
        assert_eq!(compiled.params.len(), 2);
    }

    #[test]
    fn test_parse_has_links() {
        let q = parse_query("has:links").unwrap();
        assert_eq!(q.filters, vec![Filter::Has(HasCondition::Links)]);
    }

    #[test]
    fn test_parse_has_due() {
        let q = parse_query("has:due").unwrap();
        assert_eq!(q.filters, vec![Filter::Has(HasCondition::Due)]);
    }

    #[test]
    fn test_parse_has_attachments() {
        let q = parse_query("has:attachments").unwrap();
        assert_eq!(q.filters, vec![Filter::Has(HasCondition::Attachments)]);
    }

    #[test]
    fn test_parse_linked() {
        let q = parse_query("linked:01JQ7V3X").unwrap();
        assert_eq!(q.filters, vec![Filter::Linked("01JQ7V3X".to_string())]);
    }

    #[test]
    fn test_parse_priority_comparison() {
        let q = parse_query("priority:>=medium").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Priority {
                op: CompareOp::Gte,
                value: "medium".to_string(),
                negated: false,
            }]
        );
    }

    #[test]
    fn test_parse_combined_query() {
        let q = parse_query("type:todo status:open #backend API").unwrap();
        assert_eq!(q.text_terms, vec![TextTerm::Word("API".to_string())]);
        assert_eq!(q.filters.len(), 3);
        assert_eq!(
            q.filters[0],
            Filter::Type {
                value: "todo".to_string(),
                negated: false
            }
        );
        assert_eq!(
            q.filters[1],
            Filter::Status {
                value: "open".to_string(),
                negated: false
            }
        );
        assert_eq!(
            q.filters[2],
            Filter::Tag {
                value: "backend".to_string(),
                negated: false
            }
        );
    }

    #[test]
    fn test_parse_by_filter() {
        let q = parse_query("by:alice").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::CreatedBy {
                value: "alice".to_string(),
                negated: false
            }]
        );
    }

    #[test]
    fn test_parse_negated_tag() {
        let q = parse_query("tag:!wip").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Tag {
                value: "wip".to_string(),
                negated: true
            }]
        );
    }

    #[test]
    fn test_parse_date_absolute_eq() {
        let q = parse_query("due:2026-03-01").unwrap();
        assert_eq!(
            q.filters,
            vec![Filter::Due(DateFilter::Absolute {
                op: CompareOp::Eq,
                date: "2026-03-01".to_string(),
            })]
        );
    }

    // ── Integration tests ──────────────────────────────────────────────

    #[test]
    fn test_search_fts() {
        let (_tmp, conn) = setup_test_vault();
        let frag = make_todo("SQLite indexing", "open", vec!["search".to_string()]);
        index::index_fragment(&conn, &frag, &["search".to_string()], &[]).unwrap();

        let mut q = parse_query("SQLite").unwrap();
        q.sort = SortOrder::UpdatedDesc;
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "SQLite indexing");
    }

    #[test]
    fn test_search_results_carry_type_fields() {
        let (_tmp, conn) = setup_test_vault();
        let mut risk = make_fragment_with(
            "Vendor lock-in",
            "risk",
            Some("identified"),
            None,
            None,
            vec!["infra".into()],
            "",
        );
        risk.extra_fields
            .insert("likelihood".into(), serde_json::json!("high"));
        risk.extra_fields
            .insert("impact".into(), serde_json::json!("medium"));
        risk.extra_fields
            .insert("archived".into(), serde_json::json!(false));
        index::index_fragment(&conn, &risk, &["infra".to_string()], &[]).unwrap();
        let todo = make_fragment_with(
            "Ship it",
            "todo",
            Some("open"),
            Some("high"),
            Some("2026-03-01"),
            vec![],
            "",
        );
        index::index_fragment(&conn, &todo, &[], &[]).unwrap();

        // Every select shape: plain filters, full-text with a snippet, and full-text with a tag join.
        for query in ["type:risk", "vendor", "vendor #infra"] {
            let results = search(&conn, &parse_query(query).unwrap()).unwrap();
            assert_eq!(results.len(), 1, "{query}");
            assert_eq!(
                results[0].fields.get("likelihood"),
                Some(&serde_json::json!("high"))
            );
            assert_eq!(
                results[0].fields.get("impact"),
                Some(&serde_json::json!("medium"))
            );
            // status and archived have their own members.
            assert!(
                !results[0].fields.contains_key("status")
                    && !results[0].fields.contains_key("archived")
            );
        }
        let results = search(&conn, &parse_query("type:todo").unwrap()).unwrap();
        assert_eq!(
            results[0].fields.get("priority"),
            Some(&serde_json::json!("high"))
        );
        assert_eq!(
            results[0].fields.get("due"),
            Some(&serde_json::json!("2026-03-01"))
        );
    }

    #[test]
    fn test_search_type_filter() {
        let (_tmp, conn) = setup_test_vault();
        let todo = make_todo("A todo", "open", vec![]);
        index::index_fragment(&conn, &todo, &[], &[]).unwrap();

        let q = parse_query("type:todo").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);

        let q = parse_query("type:note").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 0);
    }

    #[test]
    fn test_search_status_negation() {
        let (_tmp, conn) = setup_test_vault();
        let open = make_todo("Open task", "open", vec![]);
        let done = make_todo("Done task", "done", vec![]);
        index::index_fragment(&conn, &open, &[], &[]).unwrap();
        index::index_fragment(&conn, &done, &[], &[]).unwrap();

        let q = parse_query("status:!done").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Open task");
    }

    #[test]
    fn test_search_tag_filter_and() {
        let (_tmp, conn) = setup_test_vault();
        let frag = make_todo("Tagged", "open", vec!["a".to_string(), "b".to_string()]);
        index::index_fragment(&conn, &frag, &["a".to_string(), "b".to_string()], &[]).unwrap();

        let frag2 = make_todo("Only a", "open", vec!["a".to_string()]);
        index::index_fragment(&conn, &frag2, &["a".to_string()], &[]).unwrap();

        let q = parse_query("#a #b").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Tagged");
    }

    #[test]
    fn test_search_negated_tag() {
        let (_tmp, conn) = setup_test_vault();
        let frag1 = make_todo("With wip", "open", vec!["wip".to_string()]);
        let frag2 = make_todo("Without wip", "open", vec!["other".to_string()]);
        index::index_fragment(&conn, &frag1, &["wip".to_string()], &[]).unwrap();
        index::index_fragment(&conn, &frag2, &["other".to_string()], &[]).unwrap();

        let q = parse_query("tag:!wip").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Without wip");
    }

    #[test]
    fn test_search_phrase() {
        let (_tmp, conn) = setup_test_vault();
        let frag1 = make_fragment_with(
            "Exact phrase test",
            "note",
            None,
            None,
            None,
            vec![],
            "This has exact match inside",
        );
        let frag2 = make_fragment_with(
            "Partial",
            "note",
            None,
            None,
            None,
            vec![],
            "This has exact but not match nearby",
        );
        index::index_fragment(&conn, &frag1, &[], &[]).unwrap();
        index::index_fragment(&conn, &frag2, &[], &[]).unwrap();

        let q = parse_query("\"exact match\"").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Exact phrase test");
    }

    #[test]
    fn test_search_priority_gte() {
        let (_tmp, conn) = setup_test_vault();
        let low = make_fragment_with(
            "Low pri",
            "todo",
            Some("open"),
            Some("low"),
            None,
            vec![],
            "",
        );
        let med = make_fragment_with(
            "Med pri",
            "todo",
            Some("open"),
            Some("medium"),
            None,
            vec![],
            "",
        );
        let high = make_fragment_with(
            "High pri",
            "todo",
            Some("open"),
            Some("high"),
            None,
            vec![],
            "",
        );
        index::index_fragment(&conn, &low, &[], &[]).unwrap();
        index::index_fragment(&conn, &med, &[], &[]).unwrap();
        index::index_fragment(&conn, &high, &[], &[]).unwrap();

        let q = parse_query("priority:>=medium").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 2);
        let titles: Vec<&str> = results.iter().map(|r| r.title.as_str()).collect();
        assert!(titles.contains(&"Med pri"));
        assert!(titles.contains(&"High pri"));
    }

    #[test]
    fn test_search_has_links() {
        let (_tmp, conn) = setup_test_vault();
        let frag2 = make_fragment_with("No links", "note", None, None, None, vec![], "body");
        index::index_fragment(&conn, &frag2, &[], &[]).unwrap();
        let frag1 = make_fragment_with("With links", "note", None, None, None, vec![], "body");
        index::index_fragment(&conn, &frag1, &[], std::slice::from_ref(&frag2.id)).unwrap();
        // A link to nothing, or only to itself, isn't a link.
        let broken = make_fragment_with("Broken link", "note", None, None, None, vec![], "body");
        index::index_fragment(&conn, &broken, &[], &["01ZZZZZZZZ".to_string()]).unwrap();
        let own = make_fragment_with("Links itself", "note", None, None, None, vec![], "body");
        index::index_fragment(&conn, &own, &[], std::slice::from_ref(&own.id)).unwrap();

        let q = parse_query("has:links").unwrap();
        let results = search(&conn, &q).unwrap();
        let titles: Vec<&str> = results.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, vec!["With links"]);
    }

    #[test]
    fn test_search_has_due() {
        let (_tmp, conn) = setup_test_vault();
        let with_due = make_fragment_with(
            "Has due",
            "todo",
            Some("open"),
            None,
            Some("2026-03-01"),
            vec![],
            "",
        );
        let no_due = make_fragment_with("No due", "todo", Some("open"), None, None, vec![], "");
        index::index_fragment(&conn, &with_due, &[], &[]).unwrap();
        index::index_fragment(&conn, &no_due, &[], &[]).unwrap();

        let q = parse_query("has:due").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Has due");
    }

    #[test]
    fn test_search_linked() {
        let (_tmp, conn) = setup_test_vault();
        let target = make_fragment_with("Target", "note", None, None, None, vec![], "body");
        let linker = make_fragment_with("Linker", "note", None, None, None, vec![], "body");
        let other = make_fragment_with("Other", "note", None, None, None, vec![], "body");
        index::index_fragment(&conn, &target, &[], &[]).unwrap();
        index::index_fragment(&conn, &linker, &[], std::slice::from_ref(&target.id)).unwrap();
        index::index_fragment(&conn, &other, &[], &[]).unwrap();

        // Search for fragments linked to target's prefix
        let prefix = &target.id[..8];
        let q = parse_query(&format!("linked:{}", prefix)).unwrap();
        let results = search(&conn, &q).unwrap();
        // Should find both the linker (source) and target (target in reverse)
        let ids: Vec<&str> = results.iter().map(|r| r.id.as_str()).collect();
        assert!(ids.contains(&linker.id.as_str()));
    }

    /// `linked:` with a full ID, as the desktop's fragment graph asks, finds
    /// links both ways when the frontmatter holds only a prefix.
    #[test]
    fn test_search_linked_through_a_frontmatter_prefix() {
        let (_tmp, conn) = setup_test_vault();
        // Fixed IDs: two minted in the same millisecond share a 10-character prefix.
        let mut target = make_fragment_with("Target", "note", None, None, None, vec![], "body");
        let mut linker = make_fragment_with("Linker", "note", None, None, None, vec![], "body");
        target.id = "01KAAA0000000000000000000A".into();
        linker.id = "01JZZZZZZZZZZZZZZZZZZZZZZZ".into();
        index::index_fragment(&conn, &target, &[], &[]).unwrap();
        index::index_fragment(&conn, &linker, &[], &["01kaaa0000".into()]).unwrap();

        let ids = |q: &str| -> Vec<String> {
            search(&conn, &parse_query(q).unwrap())
                .unwrap()
                .into_iter()
                .map(|r| r.id)
                .collect()
        };
        assert_eq!(
            ids(&format!("linked:{}", target.id)),
            vec![linker.id.clone()]
        );
        assert_eq!(
            ids(&format!("linked:{}", linker.id)),
            vec![target.id.clone()]
        );
    }

    #[test]
    fn test_search_due_date_absolute() {
        let (_tmp, conn) = setup_test_vault();
        let frag1 = make_fragment_with(
            "Due soon",
            "todo",
            Some("open"),
            None,
            Some("2026-03-01"),
            vec![],
            "",
        );
        let frag2 = make_fragment_with(
            "Due later",
            "todo",
            Some("open"),
            None,
            Some("2026-06-01"),
            vec![],
            "",
        );
        index::index_fragment(&conn, &frag1, &[], &[]).unwrap();
        index::index_fragment(&conn, &frag2, &[], &[]).unwrap();

        let q = parse_query("due:<2026-04-01").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Due soon");
    }

    #[test]
    fn test_search_combined_dsl() {
        let (_tmp, conn) = setup_test_vault();
        let frag1 = make_fragment_with(
            "Important API task",
            "todo",
            Some("open"),
            Some("high"),
            None,
            vec!["backend".to_string()],
            "Implement the API endpoint",
        );
        let frag2 = make_fragment_with(
            "API docs",
            "note",
            None,
            None,
            None,
            vec!["backend".to_string()],
            "Document the API",
        );
        index::index_fragment(&conn, &frag1, &["backend".to_string()], &[]).unwrap();
        index::index_fragment(&conn, &frag2, &["backend".to_string()], &[]).unwrap();

        let q = parse_query("type:todo #backend API").unwrap();
        let results = search(&conn, &q).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Important API task");
    }

    // ── Fuzzy integration tests ────────────────────────────────────────

    fn index_simple(
        conn: &Connection,
        title: &str,
        ftype: &str,
        body: &str,
        tags: Vec<String>,
    ) -> String {
        let frag = make_fragment_with(title, ftype, None, None, None, tags.clone(), body);
        let id = frag.id.clone();
        index::index_fragment(conn, &frag, &tags, &[]).unwrap();
        id
    }

    #[test]
    fn fuzzy_search_subsequence_in_title() {
        let (_tmp, conn) = setup_test_vault();
        index_simple(&conn, "fileserver", "note", "", vec![]);
        index_simple(&conn, "filesharer", "note", "", vec![]);
        index_simple(&conn, "unrelated", "note", "", vec![]);

        let q = parse_query("flsr").unwrap();
        let hits = fuzzy_search(&conn, &q).unwrap();
        let titles: Vec<&str> = hits.iter().map(|h| h.item.title.as_str()).collect();
        assert!(titles.contains(&"fileserver"));
        assert!(titles.contains(&"filesharer"));
        assert!(!titles.contains(&"unrelated"));
    }

    #[test]
    fn fuzzy_search_matches_body() {
        let (_tmp, conn) = setup_test_vault();
        index_simple(
            &conn,
            "alpha",
            "note",
            "this body mentions xyzzy somewhere",
            vec![],
        );
        index_simple(&conn, "beta", "note", "no match here", vec![]);

        let q = parse_query("xyzzy").unwrap();
        let hits = fuzzy_search(&conn, &q).unwrap();
        let titles: Vec<&str> = hits.iter().map(|h| h.item.title.as_str()).collect();
        assert_eq!(titles, vec!["alpha"]);
    }

    #[test]
    fn fuzzy_search_combines_with_filters() {
        let (_tmp, conn) = setup_test_vault();
        index_simple(&conn, "fileserver", "todo", "", vec!["backend".to_string()]);
        index_simple(&conn, "fileshare", "note", "", vec![]);

        let q = parse_query("type:todo flsr").unwrap();
        let hits = fuzzy_search(&conn, &q).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item.title, "fileserver");
        assert_eq!(hits[0].item.fragment_type, "todo");
    }

    #[test]
    fn fuzzy_search_empty_pattern_returns_filtered_set_in_sql_order() {
        let (_tmp, conn) = setup_test_vault();
        index_simple(&conn, "first", "todo", "", vec![]);
        index_simple(&conn, "second", "note", "", vec![]);
        index_simple(&conn, "third", "todo", "", vec![]);

        let q = parse_query("type:todo").unwrap();
        let hits = fuzzy_search(&conn, &q).unwrap();
        assert_eq!(hits.len(), 2);
        let titles: Vec<&str> = hits.iter().map(|h| h.item.title.as_str()).collect();
        // Both todos present; order is updated_at DESC (which is last inserted first when timestamps tie).
        assert!(titles.contains(&"first"));
        assert!(titles.contains(&"third"));
    }

    #[test]
    fn fuzzy_search_phrase_post_filter() {
        let (_tmp, conn) = setup_test_vault();
        index_simple(
            &conn,
            "alpha doc",
            "note",
            "talks about exact thing",
            vec![],
        );
        index_simple(
            &conn,
            "alpha note",
            "note",
            "talks about something else",
            vec![],
        );

        let q = parse_query("alpha \"exact thing\"").unwrap();
        let hits = fuzzy_search(&conn, &q).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].item.title, "alpha doc");
    }

    #[test]
    fn fuzzy_search_respects_limit() {
        let (_tmp, conn) = setup_test_vault();
        for i in 0..10 {
            index_simple(&conn, &format!("alpha {}", i), "note", "", vec![]);
        }
        let mut q = parse_query("alpha").unwrap();
        q.limit = Some(3);
        let hits = fuzzy_search(&conn, &q).unwrap();
        assert_eq!(hits.len(), 3);
    }

    #[test]
    fn fuzzy_search_title_match_indices_present() {
        let (_tmp, conn) = setup_test_vault();
        index_simple(&conn, "fileserver", "note", "", vec![]);
        let q = parse_query("flsr").unwrap();
        let hits = fuzzy_search(&conn, &q).unwrap();
        assert_eq!(hits.len(), 1);
        let indices = &hits[0].title_match_indices;
        assert!(!indices.is_empty());
        for &i in indices {
            assert!(i < hits[0].item.title.chars().count() as u32);
        }
    }

    #[test]
    fn text_with_query_syntax_is_searched_as_text() {
        let (_tmp, conn) = setup_test_vault();
        index_simple(&conn, "half-baked parc_core::ops idea", "note", "", vec![]);
        for q in [
            "half-baked",
            "parc_core::ops",
            "status:",
            "idea status:",
            "say \"hi\"",
            "NOT",
            "ide*",
        ] {
            let query = parse_query(q).unwrap();
            let found = search(&conn, &query);
            assert!(found.is_ok(), "{:?} failed: {:?}", q, found.err());
        }
        let hits = search(&conn, &parse_query("half-baked").unwrap()).unwrap();
        assert_eq!(hits.len(), 1);
        let hits = search(&conn, &parse_query("ide*").unwrap()).unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn fuzzy_search_excludes_archived_by_default() {
        let (_tmp, conn) = setup_test_vault();
        // Insert an archived fragment manually
        let mut frag = make_fragment_with("findme", "note", None, None, None, vec![], "");
        frag.extra_fields
            .insert("archived".to_string(), serde_json::Value::Bool(true));
        index::index_fragment(&conn, &frag, &[], &[]).unwrap();

        let q = parse_query("findme").unwrap();
        let hits = fuzzy_search(&conn, &q).unwrap();
        assert!(hits.is_empty());

        let q = parse_query("findme is:all").unwrap();
        let hits = fuzzy_search(&conn, &q).unwrap();
        assert_eq!(hits.len(), 1);
    }

    fn titles(conn: &Connection, query: &str) -> Vec<String> {
        let mut titles: Vec<String> = search(conn, &parse_query(query).unwrap())
            .unwrap()
            .into_iter()
            .map(|r| r.title)
            .collect();
        titles.sort();
        titles
    }

    fn index_plain(conn: &Connection, frag: &Fragment) {
        index::index_fragment(conn, frag, &frag.tags, &[]).unwrap();
    }

    #[test]
    fn relative_date_comparisons_treat_the_range_as_a_whole() {
        let (_tmp, conn) = setup_test_vault();
        let (monday, sunday) = date::resolve_relative_date_to_range(&RelativeDate::ThisWeek);
        let day = |s: &str, days: i64| {
            (NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap() + chrono::Duration::days(days))
                .format("%Y-%m-%d")
                .to_string()
        };
        for (title, due) in [
            ("before", day(&monday, -1)),
            ("monday", monday.clone()),
            ("sunday", sunday.clone()),
            ("after", day(&sunday, 1)),
        ] {
            let frag =
                make_fragment_with(title, "todo", Some("open"), None, Some(&due), vec![], "");
            index_plain(&conn, &frag);
        }

        assert_eq!(titles(&conn, "due:<this-week"), vec!["before"]);
        assert_eq!(
            titles(&conn, "due:<=this-week"),
            vec!["before", "monday", "sunday"]
        );
        assert_eq!(titles(&conn, "due:>this-week"), vec!["after"]);
        assert_eq!(
            titles(&conn, "due:>=this-week"),
            vec!["after", "monday", "sunday"]
        );
        assert_eq!(titles(&conn, "due:this-week"), vec!["monday", "sunday"]);
    }

    #[test]
    fn negated_filters_keep_fragments_without_the_field() {
        let (_tmp, conn) = setup_test_vault();
        let plain = make_fragment_with("plain note", "note", None, None, None, vec![], "");
        let done = make_fragment_with(
            "done todo",
            "todo",
            Some("done"),
            Some("high"),
            None,
            vec![],
            "",
        );
        let mut by_alice = make_fragment_with(
            "alice todo",
            "todo",
            Some("open"),
            Some("low"),
            None,
            vec![],
            "",
        );
        by_alice.created_by = Some("alice".to_string());
        for frag in [&plain, &done, &by_alice] {
            index_plain(&conn, frag);
        }

        assert_eq!(
            titles(&conn, "status:!done"),
            vec!["alice todo", "plain note"]
        );
        assert_eq!(titles(&conn, "has:status status:!done"), vec!["alice todo"]);
        assert_eq!(
            titles(&conn, "priority:!high"),
            vec!["alice todo", "plain note"]
        );
        assert_eq!(titles(&conn, "by:!alice"), vec!["done todo", "plain note"]);
        // Nothing is above critical, so everything is "not above critical".
        assert_eq!(
            titles(&conn, "priority:!>critical"),
            vec!["alice todo", "done todo", "plain note"]
        );
        assert!(titles(&conn, "priority:>critical").is_empty());
    }

    #[test]
    fn full_text_snippet_survives_a_tag_filter() {
        let (_tmp, conn) = setup_test_vault();
        let frag = make_fragment_with(
            "Ferry",
            "note",
            None,
            None,
            None,
            vec!["travel".to_string()],
            "The morning ferry leaves at seven.",
        );
        index_plain(&conn, &frag);

        let results = search(&conn, &parse_query("ferry #travel").unwrap()).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].tags, vec!["travel"]);
        let snippet = results[0].snippet.as_deref().unwrap_or_default();
        assert!(snippet.contains("»ferry«"), "snippet: {snippet:?}");
    }

    #[test]
    fn linked_prefix_is_not_a_like_pattern() {
        let (_tmp, conn) = setup_test_vault();
        let target = make_fragment_with("target", "note", None, None, None, vec![], "");
        index_plain(&conn, &target);
        let source = make_fragment_with("source", "note", None, None, None, vec![], "");
        index::index_fragment(&conn, &source, &[], std::slice::from_ref(&target.id)).unwrap();

        assert_eq!(
            titles(&conn, &format!("linked:{}", target.id)),
            vec!["source"]
        );
        assert!(titles(&conn, "linked:%").is_empty());
        assert!(titles(&conn, "linked:_").is_empty());
    }

    #[test]
    fn fuzzy_search_in_files_matches_attachment_text() {
        let (_tmp, conn) = setup_test_vault();
        let with_file = make_fragment_with("Report", "note", None, None, None, vec![], "My notes.");
        let without = make_fragment_with("Turbine notes", "note", None, None, None, vec![], "");
        index_plain(&conn, &with_file);
        index_plain(&conn, &without);
        conn.execute(
            "INSERT INTO attachment_files (fragment_id, filename, size, mtime_ns, status)
             VALUES (?1, 'report.pdf', 1, 1, 'ready')",
            [&with_file.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attachment_fts (fragment_id, filename, part, text)
             VALUES (?1, 'report.pdf', 1, 'Wind turbine maintenance schedule')",
            [&with_file.id],
        )
        .unwrap();

        let fuzzy = |q: &str| -> Vec<String> {
            fuzzy_search(&conn, &parse_query(q).unwrap())
                .unwrap()
                .into_iter()
                .map(|h| h.item.title)
                .collect()
        };
        // The word is in the PDF, not the title or body; "Turbine notes" has no file.
        assert_eq!(fuzzy("turbine in:files"), vec!["Report"]);
        assert_eq!(fuzzy("in:files"), vec!["Report"]);
        assert!(fuzzy("ferry in:files").is_empty());
        assert_eq!(titles(&conn, "turbine in:files"), vec!["Report"]);
    }
}
