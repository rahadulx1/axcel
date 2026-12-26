//! How far reading a workbook has come, for whoever waits to be told: a
//! large one takes seconds, and is read away from the thread that draws.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// What reading a file is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadStage {
    /// The file is being opened, or is of a kind that does not say how far
    /// it has come.
    Opening,
    /// This many hundredths of what the package holds have been read.
    Reading(u8),
    /// Everything is read, and the formulas are being computed.
    Calculating,
}

/// Follows a file being read ([`crate::load_reporting`]). A clone follows
/// the same one, so one side can read while the other looks.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<AtomicU8>);

/// [`Progress`] holds 0 before anything is read, then the hundredths read
/// and one, then this. It only ever goes up.
const CALCULATING: u8 = u8::MAX;

impl Progress {
    pub fn stage(&self) -> LoadStage {
        match self.0.load(Ordering::Relaxed) {
            0 => LoadStage::Opening,
            CALCULATING => LoadStage::Calculating,
            n => LoadStage::Reading(n - 1),
        }
    }

    /// `done` of `total` bytes are read.
    pub(crate) fn read(&self, done: u64, total: u64) {
        let percent = done.saturating_mul(100) / total.max(1);
        self.0
            .fetch_max(percent.min(100) as u8 + 1, Ordering::Relaxed);
    }

    /// The cells are read; what is left is to compute them.
    pub(crate) fn calculating(&self) {
        self.0.store(CALCULATING, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_only_goes_forward() {
        let progress = Progress::default();
        let seen = progress.clone();
        assert_eq!(seen.stage(), LoadStage::Opening);
        progress.read(0, 200);
        assert_eq!(seen.stage(), LoadStage::Reading(0));
        progress.read(90, 200);
        progress.read(10, 200);
        assert_eq!(seen.stage(), LoadStage::Reading(45));
        // More than was promised, and nothing promised at all.
        progress.read(900, 200);
        assert_eq!(seen.stage(), LoadStage::Reading(100));
        progress.calculating();
        progress.read(1, 0);
        assert_eq!(seen.stage(), LoadStage::Calculating);
    }
}
