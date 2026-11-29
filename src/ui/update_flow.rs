//! Binds background update checks and downloads to the request that started them.
//!
//! Each request gets an identity and a cooperative cancellation flag. Only the
//! active request's progress and completion are accepted; anything else is stale.
//! This module has no egui dependency so its rules are tested headlessly.

use crate::updater::PreparedUpdate;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind {
    /// Startup check without a dialog.
    LaunchCheck,
    /// Check started from the Updates dialog.
    Check,
    Download,
}

#[derive(Clone, Debug)]
pub struct Ticket {
    pub id: u64,
    pub cancel: Arc<AtomicBool>,
}

struct Active {
    id: u64,
    kind: RequestKind,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct UpdateRequests {
    next: u64,
    active: Option<Active>,
}

impl UpdateRequests {
    /// Start a request, superseding (and cancelling) any active one.
    pub fn begin(&mut self, kind: RequestKind) -> Ticket {
        self.cancel();
        self.next += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.active = Some(Active {
            id: self.next,
            kind,
            cancel: cancel.clone(),
        });
        Ticket {
            id: self.next,
            cancel,
        }
    }

    /// Invalidate the active request and ask its worker to stop at the next checkpoint.
    pub fn cancel(&mut self) {
        if let Some(active) = self.active.take() {
            active.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn active_kind(&self) -> Option<RequestKind> {
        self.active.as_ref().map(|a| a.kind)
    }

    /// True for progress that belongs to the active request.
    pub fn accepts(&self, id: u64) -> bool {
        self.active.as_ref().is_some_and(|a| a.id == id)
    }

    /// Accept a completion: true only for the active request, which is then finished.
    pub fn finish(&mut self, id: u64) -> Option<RequestKind> {
        if self.accepts(id) {
            self.active.take().map(|a| a.kind)
        } else {
            None
        }
    }
}

/// Hand a prepared update to the installer: save pending changes, then start the
/// helper. Any failure removes the staged update and leaves the app running.
pub fn hand_off(
    prepared: &PreparedUpdate,
    save: impl FnOnce() -> Result<(), String>,
    start: impl FnOnce(&PreparedUpdate) -> Result<(), String>,
    cleanup: impl FnOnce(&Path),
) -> Result<(), String> {
    let result = save().and_then(|()| start(prepared));
    if result.is_err() {
        cleanup(&prepared.work);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::Version;
    use std::cell::RefCell;
    use std::path::PathBuf;

    fn prepared() -> PreparedUpdate {
        PreparedUpdate {
            work: PathBuf::from("work"),
            stage: PathBuf::from("work/package"),
            version: Version(9, 9, 9),
        }
    }

    #[test]
    fn cancel_and_reopen_then_check() {
        let mut requests = UpdateRequests::default();
        let download = requests.begin(RequestKind::Download);
        requests.cancel();
        assert!(
            download.cancel.load(Ordering::Relaxed),
            "worker is told to stop"
        );
        assert!(
            !requests.accepts(download.id),
            "cancelled progress is stale"
        );
        let check = requests.begin(RequestKind::Check);
        assert_eq!(requests.finish(download.id), None, "late download result");
        assert_eq!(requests.finish(check.id), Some(RequestKind::Check));
        assert_eq!(
            requests.finish(check.id),
            None,
            "completion is accepted once"
        );
    }

    #[test]
    fn new_download_makes_old_results_stale() {
        let mut requests = UpdateRequests::default();
        let first = requests.begin(RequestKind::Download);
        let second = requests.begin(RequestKind::Download);
        assert!(first.cancel.load(Ordering::Relaxed));
        assert!(!requests.accepts(first.id), "stale progress");
        assert!(requests.accepts(second.id));
        assert_eq!(requests.finish(first.id), None, "stale completion");
        assert_eq!(requests.finish(second.id), Some(RequestKind::Download));
    }

    #[test]
    fn successful_handoff_keeps_staging() {
        let cleaned = RefCell::new(false);
        let started = RefCell::new(false);
        let result = hand_off(
            &prepared(),
            || Ok(()),
            |_| {
                *started.borrow_mut() = true;
                Ok(())
            },
            |_| *cleaned.borrow_mut() = true,
        );
        assert!(result.is_ok());
        assert!(*started.borrow());
        assert!(!*cleaned.borrow());
    }

    #[test]
    fn failed_handoffs_clean_up_and_never_start() {
        let cleaned = RefCell::new(0);
        let started = RefCell::new(false);
        let failed_save = hand_off(
            &prepared(),
            || Err("disk full".into()),
            |_| {
                *started.borrow_mut() = true;
                Ok(())
            },
            |_| *cleaned.borrow_mut() += 1,
        );
        assert_eq!(failed_save.unwrap_err(), "disk full");
        assert!(
            !*started.borrow(),
            "a failed save never starts the installer"
        );
        let failed_start = hand_off(
            &prepared(),
            || Ok(()),
            |_| Err("spawn failed".into()),
            |_| *cleaned.borrow_mut() += 1,
        );
        assert!(failed_start.is_err());
        assert_eq!(*cleaned.borrow(), 2);
    }
}
