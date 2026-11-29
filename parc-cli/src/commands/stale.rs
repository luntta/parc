use std::path::Path;

use anyhow::Result;
use parc_core::config::load_config;
use parc_core::resurfacing;

pub fn run(
    vault: &Path,
    days: Option<u64>,
    types: Vec<String>,
    json: bool,
    limit: Option<usize>,
) -> Result<()> {
    let results = resurfacing::stale(vault, days, &types, limit)?;
    crate::commands::resurfacing::print_list(&results, load_config(vault)?.id_display_length, json)
}
