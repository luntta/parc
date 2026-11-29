//! A background worker thread of a long-running server: it waits for a
//! nudge, lets a burst of them settle, does its work, and stops (finishing
//! what it is doing) when dropped.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// The background work of a long-running server for one vault: meaning
/// vectors and attachment text kept up to date. Shared by the JSON-RPC router
/// and the MCP server.
pub struct VaultWorkers {
    meaning: Option<crate::meaning::Filler>,
    extractor: Option<crate::extract_filler::ExtractFiller>,
}

impl VaultWorkers {
    /// Start both workers for `vault` (each may fail to start; the server
    /// runs without it).
    pub fn spawn(vault: &std::path::Path) -> VaultWorkers {
        VaultWorkers {
            meaning: crate::meaning::Filler::spawn(vault.to_path_buf()),
            extractor: crate::extract_filler::ExtractFiller::spawn(vault.to_path_buf()),
        }
    }

    /// After any request: it may have changed a fragment, added an
    /// attachment, or come after a model was installed.
    pub fn nudge(&self) {
        if let Some(meaning) = &self.meaning {
            meaning.nudge();
        }
        if let Some(extractor) = &self.extractor {
            extractor.nudge();
        }
    }
}

pub struct Background {
    nudge: Option<SyncSender<()>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Background {
    /// Start thread `name`, which runs `work` once at start and then after
    /// each nudge, waiting `settle` first so a burst of nudges runs it once.
    /// `work` should return soon after its flag is set. `None`, with a note
    /// on stderr, when the thread can't be started: the server runs without it.
    pub fn spawn(
        name: &str,
        settle: Duration,
        mut work: impl FnMut(&AtomicBool) + Send + 'static,
    ) -> Option<Background> {
        let (nudge, nudges) = mpsc::sync_channel(1);
        let _ = nudge.try_send(());
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                lower_priority();
                while nudges.recv().is_ok() {
                    if !pause(settle, &flag) {
                        return;
                    }
                    while nudges.try_recv().is_ok() {}
                    work(&flag);
                    if flag.load(Ordering::Relaxed) {
                        return;
                    }
                }
            });
        match thread {
            Ok(thread) => Some(Background {
                nudge: Some(nudge),
                stop,
                thread: Some(thread),
            }),
            Err(e) => {
                eprintln!("parc-server: could not start {name}: {e}");
                None
            }
        }
    }

    /// Something may have changed: run the work again soon.
    pub fn nudge(&self) {
        if let Some(nudge) = &self.nudge {
            let _ = nudge.try_send(());
        }
    }
}

impl Drop for Background {
    /// Stops the thread and waits for it to finish what it is doing.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // With the sender gone, a thread waiting for a nudge wakes and ends.
        self.nudge = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Waits `settle`, in short steps; `false` if told to stop meanwhile.
fn pause(settle: Duration, stop: &AtomicBool) -> bool {
    let step = Duration::from_millis(50);
    let mut waited = Duration::ZERO;
    while waited < settle {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(step.min(settle - waited));
        waited += step;
    }
    !stop.load(Ordering::Relaxed)
}

/// Run below normal priority, so background work never slows the app. On
/// Linux the nice value is per thread and inherited by threads this one starts.
fn lower_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: plain system calls on the calling thread.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
}

/// A few bits that tell two workers of one process apart in a lease.
pub fn rand_tag() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(0);
    h.finish()
}
