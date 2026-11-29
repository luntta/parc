use std::path::Path;

use anyhow::Result;
use parc_core::config::load_config;
use parc_core::resurfacing;

use crate::render::{self, SearchSection};

pub fn run(vault: &Path, since: Option<String>, json: bool) -> Result<()> {
    let review = resurfacing::review(vault, since.as_deref())?;
    if json {
        let json_val = serde_json::json!({
            "edited": &review.edited,
            "created": &review.created,
            "decisions_accepted": &review.decisions_accepted,
            "risks_identified": &review.risks_identified,
            "open_todos_due_soon": &review.due_soon,
            "stale_todos": &review.stale_todos,
        });
        println!("{}", serde_json::to_string_pretty(&json_val)?);
        return Ok(());
    }
    let section = |title: &str, results: Vec<parc_core::search::SearchResult>| SearchSection {
        title: title.to_string(),
        total: results.len(),
        results,
    };
    let sections = vec![
        section("Edited", review.edited),
        section("Created", review.created),
        section("Decisions accepted", review.decisions_accepted),
        section("Risks identified", review.risks_identified),
        section("Open todos due soon", review.due_soon),
        section("Stale todos", review.stale_todos),
    ];
    render::print_sections(&sections, load_config(vault)?.id_display_length);
    Ok(())
}
