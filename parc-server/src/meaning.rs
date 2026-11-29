//! The meaning model in a long-running server: vectors for new and edited
//! fragments are computed in the background, at low priority, so recall can
//! use them by the time anyone asks.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parc_core::{embed, index};

use crate::background::{rand_tag, Background};

/// How long the filler waits after a nudge for more to arrive, so a burst of
/// requests (typing, which asks for recall after every pause) wakes it once.
const SETTLE: Duration = Duration::from_secs(2);

/// Fragments embedded between checks for another process's claim.
const ROUND: usize = 64;

/// How long a claim lasts unless renewed: long enough for a round.
const CLAIM_SECONDS: u64 = 120;

/// The background thread that fills in vectors. Dropping it stops the
/// thread after its current round.
pub struct Filler(Background);

impl Filler {
    /// Start the thread for `vault`. It looks at once (the model may be
    /// installed and vectors missing), then whenever nudged.
    pub fn spawn(vault: PathBuf) -> Option<Filler> {
        let holder = format!("parc-server:{}:{:x}", std::process::id(), rand_tag());
        Background::spawn("parc-meaning", SETTLE, move |stop| {
            if let Err(e) = fill(&vault, &holder, stop) {
                eprintln!("parc-server: meaning: {e}");
            }
        })
        .map(Filler)
    }

    /// Something may have changed: a write, or a new model.
    pub fn nudge(&self) {
        self.0.nudge();
    }
}

fn fill(vault: &Path, holder: &str, stop: &AtomicBool) -> Result<(), parc_core::ParcError> {
    let Some(model) = embed::shared()? else {
        return Ok(());
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1));
    let conn = index::open_index(vault)?;
    let result = (|| loop {
        if stop.load(Ordering::Relaxed)
            || !embed::claim(&conn, model.spec(), holder, CLAIM_SECONDS)?
        {
            return Ok(());
        }
        let report = embed::fill(&conn, &model, Some(ROUND), threads, &mut |_, _| {})?;
        if report.remaining == 0 {
            return Ok(());
        }
    })();
    embed::release(&conn, holder)?;
    result
}
