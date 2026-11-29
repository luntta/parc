use std::path::Path;

use anyhow::Result;
use parc_core::config::load_config;
use parc_core::resurfacing::{self, DueWhen};

pub fn run(vault: &Path, bucket: Option<String>, json: bool) -> Result<()> {
    let when: DueWhen = bucket.as_deref().unwrap_or("this-week").parse()?;
    let results = resurfacing::due(vault, when)?;
    crate::commands::resurfacing::print_list(&results, load_config(vault)?.id_display_length, json)
}
