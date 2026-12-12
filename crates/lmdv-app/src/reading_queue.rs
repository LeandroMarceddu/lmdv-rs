//! Pure reading-queue state over document paths (OI-206).
//!
//! A reading queue is an ordered set of document paths awaiting a read. It
//! carries no reading positions and does no I/O: the caller injects a `read`
//! predicate (backed by the store's existing positions) when it asks for the
//! next unread document. Keeping the queue pure makes the UI wiring and the
//! store the orchestrator's job, while this module stays deterministic and
//! easy to test.
//!
//! Order is lexicographic by path (the `Ord` of `PathBuf`), independent of
//! insertion order, so `paths()` and `next_unread()` are reproducible.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// An ordered set of document paths awaiting a read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadingQueue {
    queued: BTreeSet<PathBuf>,
}

impl ReadingQueue {
    /// Adds `path` to the queue.
    ///
    /// Returns `false` when it was already queued (a duplicate is never
    /// counted twice), `true` when it is new.
    pub fn enqueue(&mut self, path: PathBuf) -> bool {
        self.queued.insert(path)
    }

    /// Removes `path` from the queue.
    ///
    /// Returns `true` when it was queued, `false` when it was absent.
    pub fn dequeue(&mut self, path: &Path) -> bool {
        self.queued.remove(path)
    }

    /// Whether `path` is currently queued.
    pub fn contains(&self, path: &Path) -> bool {
        self.queued.contains(path)
    }

    /// The queued paths in lexicographic order.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.queued.iter().cloned().collect()
    }

    /// The first queued path (in lexicographic order) that `read` reports as
    /// unread, or `None` when every queued path is read or the queue is empty.
    ///
    /// `read` is injected: a path with a stored reading position is "read",
    /// one without is "unread". No filesystem or store access happens here.
    pub fn next_unread(&self, read: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
        self.queued.iter().find(|path| !read(path.as_path())).cloned()
    }
}
