//! Bare `parc`: the today digest and, in a terminal, the inbox and a few commands to start from.
//! Piped or redirected, it prints the digest alone, as `parc today` does.

use std::io::{self, IsTerminal};
use std::path::Path;

use crate::commands::today;
use anyhow::Result;

pub fn run(vault: &Path) -> Result<()> {
    today::run(vault, false)?;
    if !io::stdout().is_terminal() {
        return Ok(());
    }

    let inbox = inbox_count(vault)?;
    if inbox > 0 {
        let noun = if inbox == 1 { "source" } else { "sources" };
        println!("Inbox: {inbox} {noun} to read · parc inbox");
    }
    println!(
        "Capture: parc + \"text\" · Find: parc search QUERY · Related: parc recall ID · More: parc --help"
    );
    Ok(())
}

/// Sources whose status isn't settled: what the Inbox view lists. Doesn't sweep
/// `<vault>/inbox/`, so bare `parc` never moves files.
fn inbox_count(vault: &Path) -> Result<usize> {
    Ok(parc_core::resurfacing::inbox(vault)?.len())
}
