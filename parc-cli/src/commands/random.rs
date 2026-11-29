use std::path::Path;

use anyhow::Result;
use parc_core::config::load_config;
use parc_core::resurfacing;

pub fn run(
    vault: &Path,
    limit: Option<usize>,
    type_name: Option<String>,
    include_done: bool,
    json: bool,
) -> Result<()> {
    let results = resurfacing::random(
        vault,
        type_name.as_deref(),
        include_done,
        limit.unwrap_or(1),
    )?;
    crate::commands::resurfacing::print_list(&results, load_config(vault)?.id_display_length, json)
}
