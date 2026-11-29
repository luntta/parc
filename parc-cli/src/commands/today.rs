use std::path::Path;

use anyhow::Result;
use parc_core::config::load_config;
use parc_core::resurfacing;

use crate::render::{self, SearchSection};

pub fn run(vault: &Path, json: bool) -> Result<()> {
    let today = resurfacing::today(vault)?;
    if json {
        let json_val = serde_json::json!({
            "touched_today": &today.touched.results,
            "due_today_overdue": &today.due.results,
            "open_high_priority": &today.high_priority.results,
        });
        println!("{}", serde_json::to_string_pretty(&json_val)?);
        return Ok(());
    }
    let section = |title: &str, s: resurfacing::Section| SearchSection {
        title: title.to_string(),
        total: s.total,
        results: s.results,
    };
    let sections = vec![
        section("Touched today", today.touched),
        section("Due today / overdue", today.due),
        section("Open & high priority", today.high_priority),
    ];
    render::print_sections(&sections, load_config(vault)?.id_display_length);
    Ok(())
}
