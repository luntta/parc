//! What the TUI (in maintenance mode) takes from the CLI for its views. The
//! digests themselves are parc_core::resurfacing; the CLI commands print them.

use std::collections::HashSet;
use std::path::Path;

use anyhow::Result;
use chrono::Local;
use parc_core::index::open_index;
use parc_core::schema::load_schemas;
use parc_core::search::{self, Filter, SearchQuery, SearchResult};

/// A list of fragments, as `--json` or as a table.
pub fn print_list(results: &[SearchResult], id_len: usize, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(results)?);
    } else if results.is_empty() {
        println!("No fragments found.");
    } else {
        crate::render::print_table(results, id_len);
    }
    Ok(())
}

pub fn today_string() -> String {
    Local::now().date_naive().format("%Y-%m-%d").to_string()
}

pub fn days_ago_string(days: u64) -> String {
    parc_core::date::days_from_today(-i64::try_from(days).unwrap_or(i64::MAX))
}

pub fn in_days_string(days: i64) -> String {
    parc_core::date::days_from_today(days)
}

pub fn run_search(vault: &Path, query: &SearchQuery) -> Result<Vec<SearchResult>> {
    let conn = open_index(vault)?;
    Ok(search::search(&conn, query)?)
}

pub fn merge_unique(groups: Vec<Vec<SearchResult>>) -> Vec<SearchResult> {
    let mut seen = HashSet::new();
    groups
        .into_iter()
        .flatten()
        .filter(|r| seen.insert(r.id.clone()))
        .collect()
}

/// [`parc_core::resurfacing::open_work_filters`] for the TUI, whose callers
/// can't take an error: no filters when the schemas can't be read.
pub fn unfinished_status_filters(vault: &Path, type_name: &str) -> Vec<Filter> {
    load_schemas(vault)
        .map(|schemas| parc_core::resurfacing::open_work_filters(&schemas, type_name))
        .unwrap_or_default()
}
