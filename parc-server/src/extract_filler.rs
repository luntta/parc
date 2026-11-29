//! Background attachment text extraction in a long-running server: pending
//! attachments (e.g. brought in by a `git pull` or an outside edit) are
//! extracted in a low-priority background thread with a lease so two servers on
//! the same vault don't duplicate work.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parc_core::{extract, index};

use crate::background::{rand_tag, Background};

const SETTLE: Duration = Duration::from_secs(1);
const ROUND: usize = 8;
const CLAIM_SECONDS: u64 = 120;

/// Background thread that extracts pending attachment text. Dropping it
/// stops the thread after the round it is in.
pub struct ExtractFiller(Background);

impl ExtractFiller {
    pub fn spawn(vault: PathBuf) -> Option<Self> {
        let holder = format!("parc-extract:{}:{:x}", std::process::id(), rand_tag());
        Background::spawn("parc-extract", SETTLE, move |stop| {
            if let Err(e) = fill(&vault, &holder, stop) {
                eprintln!("parc-server: extract: {e}");
            }
        })
        .map(ExtractFiller)
    }

    pub fn nudge(&self) {
        self.0.nudge();
    }
}

fn fill(vault: &Path, holder: &str, stop: &AtomicBool) -> Result<(), parc_core::ParcError> {
    let conn = index::open_index(vault)?;
    if !extract::has_pending(&conn)? {
        return Ok(());
    }
    let result = (|| loop {
        if stop.load(Ordering::Relaxed) || !extract::claim_lease(&conn, holder, CLAIM_SECONDS)? {
            return Ok(());
        }
        let report = extract::store::fill_limit(vault, &conn, Some(ROUND), false)?;
        if report.remaining == 0 {
            return Ok(());
        }
    })();
    let _ = extract::release_lease(&conn, holder);
    result
}
