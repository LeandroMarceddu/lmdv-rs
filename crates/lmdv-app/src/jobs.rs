//! Generation-tagged background jobs and their per-window mailbox.
//!
//! Every completion carries the document id and the generation it was started
//! under. A window accepts a completion only while that generation is still
//! current, so a slow load can never overwrite a tab that was closed, reloaded
//! or reopened in the meantime.
//!
//! P1 spawns one short-lived Rune task per load; P2 adds the Markdown parse
//! job. Save, probe and store flush are wired here for the following slices;
//! they are not dispatched yet. P3 replaces the per-call spawns with bounded IO
//! and parse workers of 2 each, as the architecture requires for
//! typing-adjacent work; the mailbox contract does not change.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lmdv_core::{DocumentId, Draft, Eol, FileMeta, JobId, Prefs, TabId, WindowId};
use lmdv_edit::FindOptions;
use lmdv_edit::spell::{Availability, DictionaryFiles, ImportedDictionary, Spell};
use lmdv_export::{AssetResolver, ExportDoc, ExportedAsset};
use lmdv_io::AppDirs;
use lmdv_io::annotations::AnnotationFile;
use lmdv_io::store::{
    DraftIssue, PositionTable, Recent, StoreHandle, StoreIssue, UiPrefs, load_draft_reported, load_positions_reported,
    load_prefs_reported, load_recents_reported, load_ui_reported,
};
use lmdv_io::{PathPolicy, ReadError, SaveOutcome, WriteError, read_document, save_document};
use lmdv_md::MdDoc;
use rune::Waker;

/// A finished job handed back to its window.
///
/// `job` is unique process-wide; `generation` is the per-document stale guard
/// from [`GenerationTracker`].
#[derive(Debug)]
pub enum JobMsg {
    /// A document read finished.
    Loaded { job: JobId, doc: DocumentId, generation: u64, result: Result<lmdv_io::LoadedFile, ReadError> },
    /// A save finished (P3).
    Saved { job: JobId, doc: DocumentId, generation: u64, result: Result<SaveOutcome, WriteError> },
    /// A metadata probe finished (P1-03 watcher/reload).
    Probed { job: JobId, doc: DocumentId, generation: u64, result: Result<FileMeta, ReadError> },
    /// A Markdown parse finished. `revision` is the buffer revision the source
    /// came from; the receiver drops it when a newer revision exists.
    Parsed { doc: DocumentId, revision: u64, result: Result<Arc<MdDoc>, String> },
    /// A crash draft read finished (E-17). `None` when no draft exists; an
    /// `issue` means the file is unreadable and must not be overwritten (OI-169).
    DraftLoaded { doc: DocumentId, key: String, draft: Option<Draft>, issue: Option<DraftIssue> },
    /// An HTML/DOCX/PDF export finished (P5-04).
    Exported {
        job: JobId,
        doc: DocumentId,
        format: crate::share::ExportFormat,
        result: Result<crate::share::ExportOutcome, String>,
    },
    /// A whole-document rich copy finished (X-02).
    RichCopied { job: JobId, doc: DocumentId, result: Result<crate::share::RichCopy, String> },
    /// A user-initiated external open (Show in folder, Print…'s viewer).
    Opened { job: JobId, path: PathBuf, result: Result<(), String> },
    /// ADR-029's one daily release check finished. The tuple, when present, is
    /// `(tag_name, html_url)`; an error or `None` is a silent no-op in the UI.
    UpdateChecked { job: JobId, result: Result<Option<(String, String)>, String> },
    /// A store flush finished (close/quit).
    Stored { job: JobId, ok: bool },
    /// A file-browser folder listing finished (F-03–F-06).
    TreeListed { job: JobId, generation: u64, root: PathBuf, result: Result<lmdv_io::TreeListing, lmdv_io::TreeError> },
    /// A folder-wide search finished (F-13/F-14).
    Searched {
        job: JobId,
        generation: u64,
        root: PathBuf,
        query: String,
        result: Result<Vec<lmdv_io::SearchHit>, lmdv_io::TreeError>,
    },
    /// A create, remove or rename under the watched root (F-08).
    TreeChanged { root: PathBuf },
    /// The recursive folder watch could not be installed.
    TreeWatchFailed { root: PathBuf, error: String },
    /// An annotation sidecar read finished (OI-213). `NotFound` is a normal
    /// empty sidecar; the UI keeps reading either way.
    AnnotationsLoaded { job: JobId, doc: DocumentId, result: Result<AnnotationFile, ReadError> },
    /// An annotation sidecar write finished (OI-213).
    AnnotationsSaved { job: JobId, doc: DocumentId, result: Result<(), WriteError> },
    /// A one-off text write (annotation Markdown, table CSV) finished.
    TextWritten { job: JobId, path: PathBuf, kind: TextWriteKind, result: Result<(), WriteError> },
    /// A pasted or dropped asset was stored beside the document (OI-216).
    ///
    /// `markdown` is the ready-to-insert image link; an error is a notice to
    /// show. `tab` and `doc` carry the caret's context so a late answer cannot
    /// insert into a tab the user has since switched away from.
    AssetStored { job: JobId, doc: DocumentId, tab: TabId, result: Result<String, String> },
    /// A deleted or missing document's `assets/` folder was pruned on a worker
    /// (OI-217). A missing folder is a successful no-op; nothing outside that
    /// folder is ever touched. Success is silent; an error is shown as a
    /// localized notice naming the folder and the reason (OI-238).
    AssetsCleaned { job: JobId, path: PathBuf, result: Result<usize, String> },
    /// A wiki-style local link probe finished (L-03/L-11).
    ///
    /// `tab`, `doc`, `dest`, `fragment` and `placement` are the click's own
    /// context, so the completion can honor the active-tab guard and place the
    /// document exactly as the gesture asked.
    LinkResolved {
        job: JobId,
        tab: TabId,
        doc: DocumentId,
        dest: String,
        fragment: Option<String>,
        placement: crate::links::LinkPlacement,
        result: Result<Option<lmdv_io::LinkResolution>, String>,
    },
    /// A bounded document-folder inventory finished (OI-223). The pure findings
    /// engine runs on the UI thread from this data; no handler reads a folder.
    DiagnosticsScanned { job: JobId, doc: DocumentId, result: Result<Vec<(String, u64)>, String> },
    /// One local version was recorded after a save (OI-224). Failures are silent:
    /// a snapshot never speaks over the save that produced it.
    SnapshotStored { job: JobId, result: Result<Option<lmdv_io::SnapshotMeta>, String> },
    /// The bounded version list for one document finished (OI-224).
    SnapshotsListed { job: JobId, doc: DocumentId, result: Result<Vec<lmdv_io::SnapshotMeta>, String> },
    /// One version's text finished loading for the compare view (OI-224).
    SnapshotLoaded { job: JobId, doc: DocumentId, id: String, result: Result<lmdv_io::Snapshot, String> },
    /// OI-227: `git status` for the browser folder finished. `generation` guards
    /// against a folder that was re-rooted while the process ran; a refusal is
    /// returned as an error so the UI can show a notice and keep old badges.
    GitStatus { job: JobId, generation: u64, root: PathBuf, result: Result<lmdv_io::GitStatus, lmdv_io::GitError> },
    /// OI-227: the committed version of one file finished loading for the
    /// compare view. Only an explicit "Diff against HEAD" starts this job.
    GitHead { job: JobId, doc: DocumentId, result: Result<String, String> },
    /// OI-228: one EPUB 3 package was written atomically. The outcome carries
    /// the canonical path and byte count for the usual export notice.
    EpubExported { job: JobId, doc: DocumentId, result: Result<crate::share::EpubOutcome, String> },
    /// OI-244: the rename dialog's target validation and folder link scan.
    RenamePrepared {
        job: JobId,
        doc: DocumentId,
        old_path: PathBuf,
        result: Result<(PathBuf, Vec<crate::backlinks::LinkFileReport>), lmdv_io::RenameError>,
    },
    /// OI-244: the document file was moved with no overwrite.
    RenameMoved { job: JobId, doc: DocumentId, old_path: PathBuf, result: Result<PathBuf, lmdv_io::RenameError> },
    /// OI-244: unopened folder files were rewritten after a move.
    RenameRewritten { job: JobId, doc: DocumentId, old_path: PathBuf, outcomes: Vec<(PathBuf, Result<usize, String>)> },
    /// OI-249: the bounded read-only folder preview for bulk replace.
    BulkPreview { job: JobId, result: Result<crate::bulk_replace::BulkPreview, String> },
    /// OI-249: the per-file outcomes of a Replace all write job.
    BulkWritten { job: JobId, outcomes: Vec<crate::bulk_replace::BulkWriteOutcome> },
}

/// The most Markdown files one rename link scan reads from one root.
const MAX_RENAME_SCAN_FILES: usize = 4_000;

/// Validates `old_path` -> `new_path` and scans unopened Markdown files whose
/// links point at the old path.
///
/// The scan covers the folder browser root when the window passed one, the
/// source and destination folders, and the folders of open documents (nested
/// roots are folded into their ancestor) so cross-folder links and links in a
/// move's destination folder are rewritten too. Each root is bounded by
/// [`MAX_RENAME_SCAN_FILES`]; unreadable files and duplicate roots/files are
/// skipped.
fn prepare_rename_worker(
    old_abs: &Path,
    new_path: &Path,
    open_paths: &[PathBuf],
    aliases: &[String],
    scan_root: Option<&Path>,
) -> Result<(PathBuf, Vec<crate::backlinks::LinkFileReport>), lmdv_io::RenameError> {
    let target = lmdv_io::rename::prepare_move(old_abs, new_path)?;
    let open_abs: Vec<PathBuf> = open_paths.iter().map(|path| lmdv_io::absolute_lexical(path)).collect();
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut add_root = |root: Option<PathBuf>| {
        if let Some(root) = root {
            let root = lmdv_io::absolute_lexical(&root);
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    };
    add_root(scan_root.map(Path::to_path_buf));
    add_root(old_abs.parent().map(Path::to_path_buf));
    add_root(target.parent().map(Path::to_path_buf));
    for path in &open_abs {
        add_root(path.parent().map(Path::to_path_buf));
    }
    // Drop roots nested inside another root; the ancestor's walk includes them.
    roots.sort_by_key(|root| root.components().count());
    let mut scan_roots: Vec<PathBuf> = Vec::new();
    for root in roots {
        if scan_roots.iter().any(|kept| root.starts_with(kept)) {
            continue;
        }
        scan_roots.push(root);
    }
    let mut candidates = std::collections::BTreeSet::new();
    for root in &scan_roots {
        let Ok((listing, _)) = lmdv_io::tree::list_tree_capped(root, MAX_RENAME_SCAN_FILES) else { continue };
        for entry in listing.files() {
            let path = lmdv_io::absolute_lexical(&entry.path);
            if path == old_abs || open_abs.iter().any(|open| open == &path) {
                continue;
            }
            candidates.insert(path);
        }
    }
    let mut hits = Vec::new();
    for path in candidates {
        let Ok(loaded) = read_document(&path) else { continue };
        let rewrite = crate::backlinks::rewrite_links_for_move(loaded.buffer.text(), &path, old_abs, &target, aliases);
        if rewrite.replacements > 0 {
            hits.push(crate::backlinks::LinkFileReport { path, links: rewrite.replacements });
        }
    }
    Ok((target, hits))
}

/// What the asset worker reads before storing a pasted/dropped picture
/// (OI-216). The handler never opens a file itself.
#[derive(Clone, Debug)]
pub enum AssetSource {
    /// Clipboard bytes, already decoded by Rune.
    Bytes(Vec<u8>),
    /// A dropped file: the worker reads it through `PathPolicy` with its
    /// regular-file, size and device-path checks.
    File(PathBuf),
}

/// What a one-off text write produced, for the completion's notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextWriteKind {
    /// The Markdown annotation report (OI-213).
    Annotations,
    /// A table exported as CSV (OI-211).
    Csv,
}

/// The four state files read once at startup, on a worker (OI-001).
///
/// The UI thread starts this job before the first frame and waits for it at the
/// point where the saved locale must be applied, so headless scenes and the
/// first interactive frame see exactly the values the synchronous loader used
/// to provide. Only the file reads move off the thread.
#[derive(Debug, Default)]
pub struct StartupState {
    pub prefs: Prefs,
    pub ui: UiPrefs,
    pub recents: Vec<Recent>,
    pub positions: PositionTable,
    /// Corrupt/quarantined and future-schema/foreign files the writer must
    /// respect, in the loader's original order.
    pub issues: Vec<StoreIssue>,
}

/// What one image path-policy probe asked for and found (OI-049).
///
/// The key is the normalized source the view also uses, so a hit is exact and
/// never re-runs `PathPolicy`'s stat/canonicalize on the UI thread.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ImageProbeKey {
    pub(crate) root: PathBuf,
    pub(crate) source: String,
    pub(crate) allow_outside: bool,
    pub(crate) url_path: bool,
}

/// The answer to one [`ImageProbeKey`], posted by the worker to
/// `crate::images`' probe hub.
#[derive(Debug)]
pub(crate) struct ImageProbe {
    pub(crate) key: ImageProbeKey,
    pub(crate) path: Option<PathBuf>,
}

/// One window's worker→UI mailbox.
///
/// `post` is callable from any thread; the waker installed by
/// `AppSpec::setup` wakes the event loop so the next `poll` drains it.
pub struct WorkerMailbox {
    id: WindowId,
    jobs: Mutex<VecDeque<JobMsg>>,
    waker: Mutex<Option<Waker>>,
}

impl WorkerMailbox {
    /// An empty mailbox for `id`.
    pub fn new(id: WindowId) -> Self {
        Self { id, jobs: Mutex::new(VecDeque::new()), waker: Mutex::new(None) }
    }

    /// The owning window.
    pub fn id(&self) -> WindowId {
        self.id
    }

    /// Installs the UI waker (`AppSpec::setup`, or a test that wants no wake).
    pub fn attach(&self, waker: Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// Queues a completion and wakes the UI.
    pub fn post(&self, msg: JobMsg) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push_back(msg);
        }
        let waker = self.waker.lock().ok().and_then(|slot| slot.clone());
        if let Some(waker) = waker {
            waker();
        }
    }

    /// Takes every queued completion in order.
    pub fn drain(&self) -> Vec<JobMsg> {
        match self.jobs.lock() {
            Ok(mut jobs) => jobs.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Number of queued completions.
    pub fn len(&self) -> usize {
        self.jobs.lock().map_or(0, |jobs| jobs.len())
    }

    /// Whether no completion is queued.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A spellcheck completion (ADR-008, E-SPELL).
///
/// The dictionary is discovered and loaded on workers, and so is every check:
/// a frame never reads a Hunspell file or walks a paragraph.
#[derive(Debug)]
pub(crate) enum SpellMsg {
    /// The folders were scanned. `None` means no usable dictionary exists, so
    /// the settings row stays hidden.
    Discovered { generation: u64, found: Option<Availability> },
    /// A dictionary pair was parsed, or could not be.
    Loaded { generation: u64, result: Result<Arc<Spell>, String> },
    /// One text's misspelled ranges, in whole-source byte coordinates.
    Checked { job: JobId, tab: TabId, revision: u64, window: Range<usize>, whole: bool, ranges: Vec<Range<usize>> },
    /// A user-chosen Hunspell pair was copied into the app's `dictionaries`
    /// folder, or the import failed. Success is the installed pair's stem.
    DictionaryImported { result: Result<ImportedDictionary, String> },
}

/// The spellchecker's own worker mailbox.
///
/// It is separate from [`WorkerMailbox`] so adding spelling never has to teach
/// the window's job dispatcher a new [`JobMsg`]: the editor drains it in
/// `poll_spell`.
#[derive(Default)]
pub(crate) struct SpellMailbox {
    jobs: Mutex<VecDeque<SpellMsg>>,
    waker: Mutex<Option<Waker>>,
}

impl SpellMailbox {
    /// An empty mailbox.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Installs the UI waker, or replaces a stale one after a host change.
    pub(crate) fn attach(&self, waker: Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// Queues a completion and wakes the UI.
    pub(crate) fn post(&self, msg: SpellMsg) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push_back(msg);
        }
        let waker = self.waker.lock().ok().and_then(|slot| slot.clone());
        if let Some(waker) = waker {
            waker();
        }
    }

    /// Takes every queued completion in order.
    pub(crate) fn drain(&self) -> Vec<SpellMsg> {
        match self.jobs.lock() {
            Ok(mut jobs) => jobs.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }
}

/// The per-document generation counter behind job stale guards.
#[derive(Clone, Debug, Default)]
pub struct GenerationTracker {
    next: u64,
    current: HashMap<DocumentId, u64>,
}

impl GenerationTracker {
    /// Starts a new generation for `doc`, invalidating every older job.
    pub fn begin(&mut self, doc: DocumentId) -> u64 {
        self.next = self.next.wrapping_add(1);
        let generation = self.next;
        self.current.insert(doc, generation);
        generation
    }

    /// Whether `generation` is still the current one for `doc`.
    pub fn is_current(&self, doc: DocumentId, generation: u64) -> bool {
        self.current.get(&doc) == Some(&generation)
    }

    /// Accepts a completion: true only for the current generation, which is
    /// then consumed. A stale completion changes nothing.
    pub fn finish(&mut self, doc: DocumentId, generation: u64) -> bool {
        if self.is_current(doc, generation) {
            self.current.remove(&doc);
            true
        } else {
            false
        }
    }

    /// Forgets a document entirely, so every in-flight completion is stale.
    pub fn forget(&mut self, doc: DocumentId) {
        self.current.remove(&doc);
    }

    /// Forgets every document.
    pub fn clear(&mut self) {
        self.current.clear();
    }

    /// Number of documents with an in-flight generation.
    pub fn len(&self) -> usize {
        self.current.len()
    }

    /// Whether no job is in flight.
    pub fn is_empty(&self) -> bool {
        self.current.is_empty()
    }
}

/// Test-only gate that holds a save worker until a test has changed the file
/// underneath it. Path-scoped so parallel tests never block one another.
#[cfg(test)]
pub(crate) mod save_gate {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Condvar, Mutex};

    pub(crate) struct Gate {
        ready: Mutex<bool>,
        wake: Condvar,
    }

    impl Gate {
        fn new() -> Self {
            Self { ready: Mutex::new(false), wake: Condvar::new() }
        }
        pub(crate) fn wait(&self) {
            let mut ready = self.ready.lock().unwrap();
            while !*ready {
                ready = self.wake.wait(ready).unwrap();
            }
        }
        pub(crate) fn release(&self) {
            *self.ready.lock().unwrap() = true;
            self.wake.notify_all();
        }
    }

    struct Held {
        path: PathBuf,
        gate: Arc<Gate>,
    }

    static HELD: Mutex<Option<Held>> = Mutex::new(None);

    /// Holds the next save of `path` until the returned gate is released.
    pub(crate) fn hold(path: PathBuf) -> Arc<Gate> {
        let gate = Arc::new(Gate::new());
        *HELD.lock().unwrap() = Some(Held { path, gate: gate.clone() });
        gate
    }

    /// Called on the worker; waits only for the one path the test is holding.
    pub(crate) fn wait_for(path: &Path) {
        let held = HELD.lock().unwrap();
        let gate = held.as_ref().filter(|held| held.path == path).map(|held| held.gate.clone());
        drop(held);
        if let Some(gate) = gate {
            gate.wait();
        }
    }
}

/// Starts background jobs and posts their completions.
///
/// Cloning shares the job counter. The hub itself is `Send + Sync`; it holds no
/// `Rc` values.
#[derive(Clone, Debug, Default)]
pub struct JobHub {
    next: Arc<AtomicU64>,
}

impl JobHub {
    /// A hub with job ids starting at 1.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserves the next process-wide job id.
    pub fn allocate(&self) -> JobId {
        self.next.fetch_add(1, Ordering::Relaxed).saturating_add(1)
    }

    /// Reads the four startup state files on a worker and returns a one-shot
    /// receiver for the result (OI-001).
    ///
    /// The reported loaders do quarantine and schema checks too, so keeping
    /// them together here means the UI thread never stats a state file. A
    /// worker that cannot start sends a default value, so waiting always ends.
    pub fn load_startup(&self, dirs: AppDirs) -> Receiver<StartupState> {
        let (tx, rx) = channel();
        let worker_tx = tx.clone();
        let spawned = rune::task::spawn("lmdv-startup", move || {
            let prefs = load_prefs_reported(&dirs);
            let recents = load_recents_reported(&dirs);
            let positions = load_positions_reported(&dirs);
            let ui = load_ui_reported(&dirs);
            let issues = [prefs.issue, recents.issue, positions.issue, ui.issue].into_iter().flatten().collect();
            let _ = worker_tx.send(StartupState {
                prefs: prefs.value,
                ui: ui.value,
                recents: recents.value,
                positions: positions.value,
                issues,
            });
        });
        if spawned.is_err() {
            // Match the other job helpers: a spawn failure is an empty answer,
            // never a hang. The app degrades to a fresh session.
            let _ = tx.send(StartupState::default());
        }
        rx
    }

    /// Resolves one image path on a worker and sends its answer to `tx`
    /// (OI-049).
    ///
    /// The view has already applied URL/fragment/scheme policy to `key.source`;
    /// this worker only runs `PathPolicy`'s metadata probe and canonicalize,
    /// which are the expensive part. `None` is a valid answer (missing,
    /// refused or too large) and still completes the waiter.
    pub(crate) fn probe_image(&self, tx: Sender<ImageProbe>, key: ImageProbeKey) -> JobId {
        let job = self.allocate();
        let worker_tx = tx.clone();
        let worker_key = key.clone();
        let spawned = rune::task::spawn("lmdv-image-probe", move || {
            let path = PathPolicy::new(&worker_key.root)
                .with_allow_outside(worker_key.allow_outside)
                .resolve_asset(Path::new(&worker_key.source))
                .ok()
                .map(|file| file.path);
            let _ = worker_tx.send(ImageProbe { key: worker_key, path });
        });
        if spawned.is_err() {
            let _ = tx.send(ImageProbe { key, path: None });
        }
        job
    }

    /// Reads `path` and posts [`JobMsg::Loaded`] to `mailbox`.
    pub fn load(&self, mailbox: Arc<WorkerMailbox>, doc: DocumentId, path: PathBuf, generation: u64) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let spawned = rune::task::spawn("lmdv-load", move || {
            let result = read_document(&worker_path);
            worker_mailbox.post(JobMsg::Loaded { job, doc, generation, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::Loaded { job, doc, generation, result: Err(ReadError::Io { path, source: error }) });
        }
        job
    }

    /// Saves `text` to `path` and posts [`JobMsg::Saved`] (P3 wires the UI).
    #[allow(clippy::too_many_arguments)]
    pub fn save(
        &self,
        mailbox: Arc<WorkerMailbox>,
        doc: DocumentId,
        generation: u64,
        path: PathBuf,
        text: String,
        eol: Eol,
        expected: Option<FileMeta>,
        create: bool,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        #[cfg(test)]
        let gate_path = path.clone();
        let spawned = rune::task::spawn("lmdv-save", move || {
            #[cfg(test)]
            save_gate::wait_for(&gate_path);
            let result = save_document(&worker_path, &text, eol, expected, create);
            worker_mailbox.post(JobMsg::Saved { job, doc, generation, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::Saved { job, doc, generation, result: Err(WriteError::Io { path, source: error }) });
        }
        job
    }

    /// Records one bounded local version of a just-saved document (OI-224).
    ///
    /// The worker writes through `lmdv_io::snapshots`; the app never touches the
    /// file. A failure is reported only for diagnostics tests and is otherwise
    /// ignored in the UI.
    pub fn save_snapshot(&self, mailbox: Arc<WorkerMailbox>, dirs: AppDirs, path: PathBuf, text: String) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-snapshot-save", move || {
            let result = lmdv_io::record_snapshot(&dirs, &path, &text, Eol::Lf).map_err(|error| error.to_string());
            worker_mailbox.post(JobMsg::SnapshotStored { job, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::SnapshotStored { job, result: Err(error.to_string()) });
        }
        job
    }

    /// Lists the saved versions of one document (OI-224).
    pub fn list_snapshots(&self, mailbox: Arc<WorkerMailbox>, dirs: AppDirs, doc: DocumentId, path: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-snapshot-list", move || {
            let result = lmdv_io::list_snapshots(&dirs, &path).map_err(|error| error.to_string());
            worker_mailbox.post(JobMsg::SnapshotsListed { job, doc, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::SnapshotsListed { job, doc, result: Err(error.to_string()) });
        }
        job
    }

    /// Reads one saved version's text for the compare view (OI-224).
    pub fn load_snapshot(
        &self,
        mailbox: Arc<WorkerMailbox>,
        dirs: AppDirs,
        doc: DocumentId,
        path: PathBuf,
        id: String,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_id = id.clone();
        let spawned = rune::task::spawn("lmdv-snapshot-load", move || {
            let result = lmdv_io::load_snapshot(&dirs, &path, &worker_id).map_err(|error| error.to_string());
            worker_mailbox.post(JobMsg::SnapshotLoaded { job, doc, id: worker_id, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::SnapshotLoaded { job, doc, id, result: Err(error.to_string()) });
        }
        job
    }

    /// Gathers the bounded folder inventory used by the diagnostics panel (OI-223).
    pub fn scan_diagnostics(&self, mailbox: Arc<WorkerMailbox>, doc: DocumentId, folder: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-diagnostics", move || {
            let result = lmdv_io::diagnostics::inventory(&folder).map_err(|error| error.to_string());
            worker_mailbox.post(JobMsg::DiagnosticsScanned { job, doc, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::DiagnosticsScanned { job, doc, result: Err(error.to_string()) });
        }
        job
    }

    /// Reads `path` metadata and posts [`JobMsg::Probed`].
    pub fn probe(&self, mailbox: Arc<WorkerMailbox>, doc: DocumentId, path: PathBuf, generation: u64) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let spawned = rune::task::spawn("lmdv-probe", move || {
            let result = lmdv_io::probe(&worker_path);
            worker_mailbox.post(JobMsg::Probed { job, doc, generation, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::Probed { job, doc, generation, result: Err(ReadError::Io { path, source: error }) });
        }
        job
    }

    /// Parses `source` and posts [`JobMsg::Parsed`].
    ///
    /// Parsing is pure (`lmdv-md` has no Rune dependency) and `MdDoc` is
    /// `Send`, so the whole parse runs on the worker. A panic in the parser is
    /// caught here and reported as a render failure, so a malformed input never
    /// takes the process down (M-34).
    pub fn parse(&self, mailbox: Arc<WorkerMailbox>, doc: DocumentId, revision: u64, source: Arc<str>) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-parse", move || {
            let result = crate::export_io::parse_snapshot(&source, revision);
            worker_mailbox.post(JobMsg::Parsed { doc, revision, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::Parsed {
                doc,
                revision,
                result: Err(format!("the parse worker could not start: {error}")),
            });
        }
        job
    }

    /// Reads one crash draft and posts [`JobMsg::DraftLoaded`].
    pub fn load_draft(&self, mailbox: Arc<WorkerMailbox>, doc: DocumentId, key: String, dirs: AppDirs) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_key = key.clone();
        let spawned = rune::task::spawn("lmdv-draft", move || {
            let loaded = load_draft_reported(&dirs, &worker_key);
            worker_mailbox.post(JobMsg::DraftLoaded { doc, key: worker_key, draft: loaded.value, issue: loaded.issue });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::DraftLoaded { doc, key, draft: None, issue: None });
        }
        job
    }

    /// Reads one annotation sidecar on a worker and posts
    /// [`JobMsg::AnnotationsLoaded`] (OI-213).
    ///
    /// A missing sidecar is a normal `ReadError::NotFound`; the UI turns it
    /// into an empty annotation set and never blocks reading.
    pub fn load_annotations(&self, mailbox: Arc<WorkerMailbox>, doc: DocumentId, path: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let spawned = rune::task::spawn("lmdv-annotations-load", move || {
            let result = lmdv_io::annotations::load(&worker_path);
            worker_mailbox.post(JobMsg::AnnotationsLoaded { job, doc, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::AnnotationsLoaded { job, doc, result: Err(ReadError::Io { path, source: error }) });
        }
        job
    }

    /// Writes one annotation sidecar on a worker and posts
    /// [`JobMsg::AnnotationsSaved`] (OI-213).
    pub fn save_annotations(
        &self,
        mailbox: Arc<WorkerMailbox>,
        doc: DocumentId,
        path: PathBuf,
        file: AnnotationFile,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let spawned = rune::task::spawn("lmdv-annotations-save", move || {
            let result = lmdv_io::annotations::save(&worker_path, &file);
            worker_mailbox.post(JobMsg::AnnotationsSaved { job, doc, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::AnnotationsSaved { job, doc, result: Err(WriteError::Io { path, source: error }) });
        }
        job
    }

    /// Writes one derived text file on a worker and posts
    /// [`JobMsg::TextWritten`].
    ///
    /// Used by the annotation Markdown report (OI-213) and the table CSV
    /// export (OI-211). The write goes through `lmdv-io`'s atomic writer, like
    /// every other file this app produces; no handler touches the filesystem.
    pub fn write_text(&self, mailbox: Arc<WorkerMailbox>, path: PathBuf, text: String, kind: TextWriteKind) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let error_path = path.clone();
        let spawned = rune::task::spawn("lmdv-text-write", move || {
            let result = lmdv_io::save_document(&worker_path, &text, Eol::Lf, None, true).map(|_| ());
            worker_mailbox.post(JobMsg::TextWritten { job, path: worker_path, kind, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::TextWritten {
                job,
                path,
                kind,
                result: Err(WriteError::Io { path: error_path, source: error }),
            });
        }
        job
    }

    /// Stores a pasted or dropped picture into the document's `assets/` folder
    /// and posts [`JobMsg::AssetStored`] with the Markdown link to insert
    /// (OI-216).
    ///
    /// The handler only plans the destination; the bytes are read (for a drop)
    /// and written here, through `lmdv-io`'s policy-checked assets API. The
    /// link is inserted by the UI only after the write has succeeded.
    pub fn store_asset(
        &self,
        mailbox: Arc<WorkerMailbox>,
        doc: DocumentId,
        tab: TabId,
        document: PathBuf,
        name: String,
        source: AssetSource,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_document = document.clone();
        let spawned = rune::task::spawn("lmdv-asset-store", move || {
            let result = (|| -> Result<String, String> {
                let bytes = match source {
                    AssetSource::Bytes(bytes) => bytes,
                    AssetSource::File(path) => {
                        let root = worker_document
                            .parent()
                            .filter(|parent| !parent.as_os_str().is_empty())
                            .unwrap_or(Path::new("."));
                        let (_, bytes) = PathPolicy::new(root)
                            .with_allow_outside(true)
                            .read_asset(&path)
                            .map_err(|error| error.to_string())?;
                        bytes
                    }
                };
                // OI-217: a repeated paste/drop name is never returned as
                // AlreadyExists. Retry with `name-1`, `name-2`, … while keeping
                // the no-overwrite guarantee (`store_bytes` opens with
                // `create_new`), so a race with another writer cannot clobber
                // an asset either.
                let mut suffix = 0u32;
                let stored = loop {
                    let candidate = lmdv_io::assets::unique_asset_name(&name, suffix);
                    match lmdv_io::assets::store_bytes(&worker_document, &candidate, &bytes) {
                        Ok(stored) => break stored,
                        Err(WriteError::Io { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists => {
                            suffix = suffix.saturating_add(1);
                            if suffix == u32::MAX {
                                return Err("too many assets share this name".to_owned());
                            }
                        }
                        Err(error) => return Err(error.to_string()),
                    }
                };
                let relative = stored.relative.to_string_lossy();
                Ok(format!("![]({})", lmdv_io::assets::markdown_destination(&relative)))
            })();
            worker_mailbox.post(JobMsg::AssetStored { job, doc, tab, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::AssetStored {
                job,
                doc,
                tab,
                result: Err(format!("the asset worker could not start: {error}")),
            });
        }
        job
    }

    /// Prunes a deleted or missing document's `assets/` folder on a worker
    /// (OI-217).
    ///
    /// The caller (a watcher `Removed` event or a `NotFound` load) supplies only
    /// the path; all filesystem access stays in `lmdv_io::assets::cleanup`.
    /// With no references, every loose file directly inside that folder is
    /// removed; a missing folder or sidecar is a no-op. A successful completion
    /// is silent; a failure reaches the user as a localized error notice
    /// naming the folder and the reason (OI-238).
    pub fn cleanup_assets(&self, mailbox: Arc<WorkerMailbox>, path: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let spawned = rune::task::spawn("lmdv-assets-cleanup", move || {
            let result = lmdv_io::assets::cleanup(&worker_path, &[]).map_err(|error| error.to_string());
            worker_mailbox.post(JobMsg::AssetsCleaned { job, path: worker_path, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::AssetsCleaned {
                job,
                path,
                result: Err(format!("the asset cleanup worker could not start: {error}")),
            });
        }
        job
    }

    /// Flushes the store on a worker and posts [`JobMsg::Stored`].
    pub fn flush(&self, mailbox: Arc<WorkerMailbox>, store: StoreHandle, timeout: Duration) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-store-flush", move || {
            let ok = store.flush(timeout);
            worker_mailbox.post(JobMsg::Stored { job, ok });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::Stored { job, ok: false });
        }
        job
    }

    /// OI-244: validates a rename target and scans the document's folder for
    /// unopened files linking to the old path.
    ///
    /// The scan is bounded by `list_tree`; unreadable files are skipped, and a
    /// listing error leaves the open-document analysis intact.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_rename(
        &self,
        mailbox: Arc<WorkerMailbox>,
        doc: DocumentId,
        old_path: PathBuf,
        new_path: PathBuf,
        open_paths: Vec<PathBuf>,
        aliases: Vec<String>,
        scan_root: Option<PathBuf>,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_old = old_path.clone();
        let worker_new = new_path.clone();
        let worker_open = open_paths.clone();
        let worker_aliases = aliases.clone();
        let worker_scan = scan_root.clone();
        let fallback_old = old_path.clone();
        let fallback_new = new_path.clone();
        let spawned = rune::task::spawn("lmdv-rename-prepare", move || {
            let old_abs = lmdv_io::absolute_lexical(&worker_old);
            let result =
                prepare_rename_worker(&old_abs, &worker_new, &worker_open, &worker_aliases, worker_scan.as_deref());
            worker_mailbox.post(JobMsg::RenamePrepared { job, doc, old_path: worker_old, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::RenamePrepared {
                job,
                doc,
                old_path: fallback_old.clone(),
                result: Err(lmdv_io::RenameError::Io {
                    from: fallback_old,
                    to: fallback_new,
                    source: io::Error::other(error.to_string()),
                }),
            });
        }
        job
    }

    /// OI-244: moves one document file with no overwrite on a worker.
    pub fn move_document(
        &self,
        mailbox: Arc<WorkerMailbox>,
        doc: DocumentId,
        old_path: PathBuf,
        new_path: PathBuf,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_old = old_path.clone();
        let worker_new = new_path.clone();
        let fallback_old = old_path.clone();
        let fallback_new = new_path.clone();
        let spawned = rune::task::spawn("lmdv-rename-move", move || {
            let result = lmdv_io::rename::move_file(&worker_old, &worker_new);
            worker_mailbox.post(JobMsg::RenameMoved { job, doc, old_path: worker_old, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::RenameMoved {
                job,
                doc,
                old_path: fallback_old.clone(),
                result: Err(lmdv_io::RenameError::Io {
                    from: fallback_old,
                    to: fallback_new,
                    source: io::Error::other(error.to_string()),
                }),
            });
        }
        job
    }

    /// OI-244: rewrites link references in unopened folder files on a worker,
    /// saving each through `save_document` with the file's own EOL and expected
    /// metadata. Every file outcome is reported, even after an earlier failure.
    pub fn rewrite_rename_links(
        &self,
        mailbox: Arc<WorkerMailbox>,
        doc: DocumentId,
        old_path: PathBuf,
        new_path: PathBuf,
        files: Vec<PathBuf>,
        aliases: Vec<String>,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_old = old_path.clone();
        let worker_new = new_path.clone();
        let worker_files = files.clone();
        let worker_aliases = aliases.clone();
        let fallback_old = old_path.clone();
        let fallback_files = files.clone();
        let spawned = rune::task::spawn("lmdv-rename-rewrite", move || {
            let old_abs = lmdv_io::absolute_lexical(&worker_old);
            let new_abs = lmdv_io::absolute_lexical(&worker_new);
            let outcomes: Vec<(PathBuf, Result<usize, String>)> = worker_files
                .iter()
                .map(|path| {
                    let result = (|| -> Result<usize, String> {
                        let loaded = read_document(path).map_err(|error| error.to_string())?;
                        let rewrite = crate::backlinks::rewrite_links_for_move(
                            loaded.buffer.text(),
                            path,
                            &old_abs,
                            &new_abs,
                            &worker_aliases,
                        );
                        if rewrite.replacements == 0 {
                            return Ok(0);
                        }
                        save_document(path, &rewrite.text, loaded.buffer.eol(), Some(loaded.meta), false)
                            .map_err(|error| error.to_string())?;
                        Ok(rewrite.replacements)
                    })();
                    (path.clone(), result)
                })
                .collect();
            worker_mailbox.post(JobMsg::RenameRewritten { job, doc, old_path: worker_old, outcomes });
        });
        if let Err(error) = spawned {
            let message = error.to_string();
            mailbox.post(JobMsg::RenameRewritten {
                job,
                doc,
                old_path: fallback_old,
                outcomes: fallback_files.into_iter().map(|path| (path, Err(message.clone()))).collect(),
            });
        }
        job
    }

    /// OI-249: scans the browser folder root on a worker for bulk-replace
    /// matches. Nothing is written; the scan uses the bounded tree walk and
    /// size/match caps from [`crate::bulk_replace`].
    pub fn preview_bulk_replace(
        &self,
        mailbox: Arc<WorkerMailbox>,
        root: PathBuf,
        query: String,
        replacement: String,
        options: FindOptions,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_root = root.clone();
        let worker_query = query.clone();
        let worker_replacement = replacement.clone();
        let spawned = rune::task::spawn("lmdv-bulk-preview", move || {
            let result = crate::bulk_replace::scan_folder(
                &worker_root,
                &worker_query,
                &worker_replacement,
                &options,
                &crate::bulk_replace::BulkLimits::default(),
            );
            worker_mailbox.post(JobMsg::BulkPreview { job, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::BulkPreview {
                job,
                result: Err(format!("the bulk preview worker could not start: {error}")),
            });
        }
        job
    }

    /// OI-249: writes the previewed files on a worker through the normal save
    /// path, skipping files that changed on disk or are open and dirty.
    pub fn write_bulk_replace(
        &self,
        mailbox: Arc<WorkerMailbox>,
        query: String,
        replacement: String,
        options: FindOptions,
        targets: Vec<crate::bulk_replace::BulkWriteTarget>,
        dirty_paths: std::collections::BTreeSet<PathBuf>,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let fallback_targets = targets.clone();
        let spawned = rune::task::spawn("lmdv-bulk-write", move || {
            let outcomes = crate::bulk_replace::write_targets(&query, &replacement, &options, &targets, &dirty_paths);
            worker_mailbox.post(JobMsg::BulkWritten { job, outcomes });
        });
        if let Err(error) = spawned {
            let message = format!("the bulk replace worker could not start: {error}");
            let outcomes = fallback_targets
                .into_iter()
                .map(|target| crate::bulk_replace::BulkWriteOutcome::Skipped {
                    path: target.path,
                    reason: crate::bulk_replace::BulkSkipReason::Failed,
                    detail: Some(message.clone()),
                    matches: target.matches,
                })
                .collect();
            mailbox.post(JobMsg::BulkWritten { job, outcomes });
        }
        job
    }

    /// Runs one whole-document rich copy and posts [`JobMsg::RichCopied`].
    ///
    /// The worker resolves pictures, formulas and diagrams and serializes the
    /// inline-styled fragment; only the UI handler writes the clipboard.
    pub fn copy_rich(&self, mailbox: Arc<WorkerMailbox>, spec: crate::share::RichCopySpec) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let doc = spec.doc;
        let spawned = rune::task::spawn("lmdv-rich-copy", move || {
            let result = crate::export_io::run_rich_copy(&spec);
            worker_mailbox.post(JobMsg::RichCopied { job, doc, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::RichCopied { job, doc, result: Err("the copy worker could not start".to_owned()) });
        }
        job
    }

    /// Runs one HTML/DOCX/PDF export and posts [`JobMsg::Exported`].
    ///
    /// The model, options and destination are owned by the worker; the UI
    /// keeps only the job id. Building and writing happen on the worker, so a
    /// large document or a slow disk never blocks a frame (ADR-017).
    pub fn export(&self, mailbox: Arc<WorkerMailbox>, spec: crate::share::ExportSpec) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let doc = spec.doc;
        let format = spec.format;
        let spawned = rune::task::spawn("lmdv-export", move || {
            let result = crate::export_io::run_export(&spec);
            worker_mailbox.post(JobMsg::Exported { job, doc, format, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::Exported {
                job,
                doc,
                format,
                result: Err("the export worker could not start".to_owned()),
            });
        }
        job
    }

    /// Probes a local link's wiki-style spellings on a worker and posts
    /// [`JobMsg::LinkResolved`] (L-03).
    ///
    /// The candidate order and canonicalization live in
    /// [`lmdv_io::resolve_document_link`]; this method only carries the click's
    /// placement context back so the UI can honor its active-tab guard.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_link(
        &self,
        mailbox: Arc<WorkerMailbox>,
        tab: TabId,
        doc: DocumentId,
        dest: String,
        fragment: Option<String>,
        placement: crate::links::LinkPlacement,
        root: PathBuf,
        path: PathBuf,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_dest = dest.clone();
        let worker_fragment = fragment.clone();
        let spawned = rune::task::spawn("lmdv-link", move || {
            let result = lmdv_io::resolve_document_link(&root, &path).map_err(|error| error.to_string());
            worker_mailbox.post(JobMsg::LinkResolved {
                job,
                tab,
                doc,
                dest: worker_dest,
                fragment: worker_fragment,
                placement,
                result,
            });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::LinkResolved {
                job,
                tab,
                doc,
                dest,
                fragment,
                placement,
                result: Err("the link worker could not start".to_owned()),
            });
        }
        job
    }

    /// Opens a path with the desktop handler on a worker and posts
    /// [`JobMsg::Opened`].
    pub fn open_external(&self, mailbox: Arc<WorkerMailbox>, path: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let spawned = rune::task::spawn("lmdv-open", move || {
            let result = crate::export_io::open_external_path(&worker_path);
            worker_mailbox.post(JobMsg::Opened { job, path: worker_path, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::Opened { job, path, result: Err("the open worker could not start".to_owned()) });
        }
        job
    }

    /// Performs the process's one daily read-only release check on a worker
    /// and posts [`JobMsg::UpdateChecked`] to `mailbox` (ADR-029).
    ///
    /// The worker only reads GitHub's `releases/latest` JSON. It never
    /// downloads an asset, opens a URL or touches the preferences; the caller
    /// stamps the day before dispatch and the UI decides whether to ask.
    pub fn check_latest_release(&self, mailbox: Arc<WorkerMailbox>, current_version: String) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-update-check", move || {
            let result = lmdv_io::update::check_latest(&current_version);
            worker_mailbox.post(JobMsg::UpdateChecked { job, result });
        });
        if let Err(error) = spawned {
            mailbox.post(JobMsg::UpdateChecked {
                job,
                result: Err(format!("the release-check worker could not start: {error}")),
            });
        }
        job
    }

    /// Reveals a path in the desktop's file manager on a worker and posts
    /// [`JobMsg::Opened`]. The file manager selects the file where it can
    /// (X-05, OI-104); the handler never spawns a process.
    pub fn reveal(&self, mailbox: Arc<WorkerMailbox>, path: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let spawned = rune::task::spawn("lmdv-reveal", move || {
            let result = crate::export_io::reveal_path(&worker_path);
            worker_mailbox.post(JobMsg::Opened { job, path: worker_path, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::Opened { job, path, result: Err("the reveal worker could not start".to_owned()) });
        }
        job
    }

    /// Lists one folder for the file browser and posts [`JobMsg::TreeListed`].
    ///
    /// The walk happens on a worker (F-03): a slow FUSE folder must never block
    /// a frame. `generation` is the window's listing token; a completion for an
    /// older root is dropped when it lands.
    pub fn list_tree(&self, mailbox: Arc<WorkerMailbox>, root: PathBuf, generation: u64) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_root = root.clone();
        let spawned = rune::task::spawn("lmdv-tree", move || {
            let result = lmdv_io::tree::list_tree(&worker_root);
            worker_mailbox.post(JobMsg::TreeListed { job, generation, root: worker_root, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::TreeListed {
                job,
                generation,
                root,
                result: Err(lmdv_io::TreeError::Io {
                    path: PathBuf::new(),
                    source: std::io::Error::other("the listing worker could not start"),
                }),
            });
        }
        job
    }

    /// Searches one folder for the file browser and posts [`JobMsg::Searched`].
    ///
    /// The search reads every Markdown file under the root, so it is a worker
    /// job like the listing. `generation` invalidates a superseded query.
    pub fn search_tree(&self, mailbox: Arc<WorkerMailbox>, root: PathBuf, query: String, generation: u64) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_root = root.clone();
        let worker_query = query.clone();
        let spawned = rune::task::spawn("lmdv-search", move || {
            let result = lmdv_io::tree::search_tree(&worker_root, &worker_query);
            worker_mailbox.post(JobMsg::Searched { job, generation, root: worker_root, query: worker_query, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::Searched {
                job,
                generation,
                root,
                query,
                result: Err(lmdv_io::TreeError::Io {
                    path: PathBuf::new(),
                    source: std::io::Error::other("the search worker could not start"),
                }),
            });
        }
        job
    }

    /// Scans the Hunspell folders and posts [`SpellMsg::Discovered`].
    ///
    /// Reading a folder is file I/O, so it never runs on the UI thread
    /// (ADR-008). The scan only looks for `.aff`/`.dic` pairs; parsing happens
    /// in [`Self::load_spelling`] when the editor actually needs the checker.
    pub(crate) fn discover_spelling(
        &self,
        mailbox: Arc<SpellMailbox>,
        generation: u64,
        roots: Vec<PathBuf>,
        tags: Vec<String>,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-spell-dict", move || {
            let found = lmdv_edit::spell::discover(&roots, &tags);
            worker_mailbox.post(SpellMsg::Discovered { generation, found });
        });
        if spawned.is_err() {
            mailbox.post(SpellMsg::Discovered { generation, found: None });
        }
        job
    }

    /// Parses one dictionary pair and posts [`SpellMsg::Loaded`].
    ///
    /// spellbook's own documentation asks for this to stay off the main
    /// thread: a large dictionary takes tens to hundreds of milliseconds.
    pub(crate) fn load_spelling(&self, mailbox: Arc<SpellMailbox>, generation: u64, files: DictionaryFiles) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-spell-load", move || {
            let result = Spell::open(&files).map(Arc::new).map_err(|error| error.to_string());
            worker_mailbox.post(SpellMsg::Loaded { generation, result });
        });
        if spawned.is_err() {
            mailbox
                .post(SpellMsg::Loaded { generation, result: Err("the spellcheck worker could not start".to_owned()) });
        }
        job
    }

    /// Copies a chosen `.dic`/sibling `.aff` pair into `app_data/dictionaries`
    /// and posts [`SpellMsg::DictionaryImported`].
    ///
    /// Validation, parsing and the atomic copies all happen on the worker;
    /// the UI only asks for the path and resets discovery when it lands.
    pub(crate) fn import_spelling(&self, mailbox: Arc<SpellMailbox>, app_data: PathBuf, dic_path: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let spawned = rune::task::spawn("lmdv-spell-import", move || {
            let result = lmdv_edit::spell::import_dictionary(&dic_path, &app_data);
            worker_mailbox.post(SpellMsg::DictionaryImported { result });
        });
        if spawned.is_err() {
            mailbox.post(SpellMsg::DictionaryImported {
                result: Err("the dictionary import worker could not start".to_owned()),
            });
        }
        job
    }

    /// Checks one text slice against a loaded dictionary and posts
    /// [`SpellMsg::Checked`].
    ///
    /// `window` is the slice's whole-source range; the returned ranges are
    /// shifted into it. `whole` says the slice is the entire buffer, so the
    /// single field may paint every range.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check_spelling(
        &self,
        mailbox: Arc<SpellMailbox>,
        tab: TabId,
        revision: u64,
        spell: Arc<Spell>,
        window: Range<usize>,
        text: String,
        whole: bool,
    ) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let base = window.start;
        let returned = window.clone();
        let spawned = rune::task::spawn("lmdv-spell-check", move || {
            let ranges =
                spell.check(&text).into_iter().map(|range| base + range.start..base + range.end).collect::<Vec<_>>();
            worker_mailbox.post(SpellMsg::Checked { job, tab, revision, window: returned, whole, ranges });
        });
        if spawned.is_err() {
            mailbox.post(SpellMsg::Checked { job, tab, revision, window, whole, ranges: Vec::new() });
        }
        job
    }

    /// OI-227: runs `git status --porcelain` for `root` on a worker.
    ///
    /// Nothing polls: the browser asks only on an explicit command. The worker
    /// owns a copy of the folder and posts the result with the generation the
    /// request was made under, so a re-rooted pane discards a late answer.
    pub fn git_status(&self, mailbox: Arc<WorkerMailbox>, generation: u64, root: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_root = root.clone();
        let spawned = rune::task::spawn("lmdv-git-status", move || {
            let result = lmdv_io::git_status(&worker_root);
            worker_mailbox.post(JobMsg::GitStatus { job, generation, root: worker_root, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::GitStatus {
                job,
                generation,
                root,
                result: Err(lmdv_io::GitError::Failed("the git worker could not start".to_owned())),
            });
        }
        job
    }

    /// OI-227: reads `HEAD:<relative>` for one document on a worker, for the
    /// "Diff against HEAD" compare view. Another explicit, one-shot request.
    pub fn git_head(&self, mailbox: Arc<WorkerMailbox>, doc: DocumentId, root: PathBuf, relative: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_root = root.clone();
        let worker_relative = relative.clone();
        let spawned = rune::task::spawn("lmdv-git-head", move || {
            let result = lmdv_io::git_head_file(&worker_root, &worker_relative).map_err(|error| error.to_string());
            worker_mailbox.post(JobMsg::GitHead { job, doc, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::GitHead { job, doc, result: Err("the git worker could not start".to_owned()) });
        }
        job
    }

    /// OI-233: reads `HEAD:<relative>` for one document, resolving the worktree
    /// root from the document's own path on the worker. Unlike [`Self::git_head`]
    /// this needs no prior status request and no browser root, so a document in
    /// a nested subfolder still finds its HEAD. The completion is the same
    /// one-shot [`JobMsg::GitHead`], with the same notice-on-refusal behavior.
    pub fn git_head_from_path(&self, mailbox: Arc<WorkerMailbox>, doc: DocumentId, path: PathBuf) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let worker_path = path.clone();
        let spawned = rune::task::spawn("lmdv-git-head", move || {
            let result = lmdv_io::git_head_file_from_path(&worker_path).map_err(|error| error.to_string());
            worker_mailbox.post(JobMsg::GitHead { job, doc, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::GitHead { job, doc, result: Err("the git worker could not start".to_owned()) });
        }
        job
    }

    /// OI-228: builds and writes one EPUB 3 package on the export worker.
    ///
    /// The snapshot, options and destination are owned by the worker. Assets go
    /// through the same `PathPolicy` as the other formats and the target is
    /// written through `atomic::write_atomic` (X-15).
    pub fn export_epub(&self, mailbox: Arc<WorkerMailbox>, spec: crate::share::EpubSpec) -> JobId {
        let job = self.allocate();
        let worker_mailbox = mailbox.clone();
        let doc = spec.doc;
        let spawned = rune::task::spawn("lmdv-epub-export", move || {
            let result = run_epub_export(&spec);
            worker_mailbox.post(JobMsg::EpubExported { job, doc, result });
        });
        if spawned.is_err() {
            mailbox.post(JobMsg::EpubExported { job, doc, result: Err("the EPUB worker could not start".to_owned()) });
        }
        job
    }
}

/// Builds one EPUB from a snapshot and writes it atomically (OI-228).
///
/// Kept here rather than in `export_io`: the existing `ExportFormat` match in
/// that module is intentionally closed at three writers, and EPUB reuses the
/// same model and path rules without changing those call sites.
fn run_epub_export(spec: &crate::share::EpubSpec) -> Result<crate::share::EpubOutcome, String> {
    let assets = EpubAssets::for_source(spec.options.source_path.as_deref());
    let model = crate::export_io::parse_snapshot(&spec.source, spec.revision)?;
    let mut options = spec.options.clone();
    options.title = Some(crate::share::export_title_text(&model, &spec.title_base));
    let doc = ExportDoc::from_md(&model, &options, &assets).map_err(|error| error.to_string())?;
    let bytes = lmdv_export::export_epub_doc(&doc)?;
    let path = crate::export_io::write_export(&spec.path, &bytes)?;
    Ok(crate::share::EpubOutcome { path, bytes: bytes.len() as u64 })
}

/// The EPUB job's picture resolver: the document folder bounds local images,
/// and Mermaid diagrams come from the reader's own static SVG renderer.
struct EpubAssets {
    root: Option<PathBuf>,
}

impl EpubAssets {
    fn for_source(source_path: Option<&Path>) -> Self {
        Self {
            root: source_path
                .and_then(Path::parent)
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(Path::to_path_buf),
        }
    }

    fn subtitle_track(&self, src: &str) -> Option<ExportedAsset> {
        crate::export_io::subtitle_asset(self.root.as_deref()?, src)
    }

    fn picture(&self, src: &str) -> Option<ExportedAsset> {
        let src = src.trim();
        if src.is_empty() || src.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:")) {
            return None;
        }
        let root = self.root.as_deref()?;
        let local = src.strip_prefix("file://").unwrap_or(src);
        let local = local.strip_prefix("localhost/").map(|rest| format!("/{rest}")).unwrap_or_else(|| local.to_owned());
        let policy = PathPolicy::new(root);
        let (resolved, bytes) = policy.read_asset(Path::new(&local)).ok()?;
        if bytes.is_empty() {
            return None;
        }
        let mime = match resolved
            .path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("gif") => "image/gif",
            Some("webp") => "image/webp",
            Some("avif") => "image/avif",
            Some("bmp") => "image/bmp",
            Some("svg") => "image/svg+xml",
            _ if bytes.starts_with(b"\x89PNG") => "image/png",
            _ if bytes.starts_with(b"\xff\xd8") => "image/jpeg",
            _ if bytes.starts_with(b"GIF8") => "image/gif",
            _ if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => "image/webp",
            _ => "image/png",
        };
        Some(ExportedAsset::new(mime, bytes))
    }
}

impl AssetResolver for EpubAssets {
    fn image(&self, src: &str, _alt: &str) -> Option<ExportedAsset> {
        self.picture(src)
    }

    fn diagram(&self, source: &str) -> Option<ExportedAsset> {
        crate::export_io::diagram_svg(source).map(|svg| ExportedAsset::new("image/svg+xml", svg))
    }

    fn subtitle(&self, src: &str) -> Option<ExportedAsset> {
        self.subtitle_track(src)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use tempfile::{NamedTempFile, TempDir};

    use super::*;
    use crate::test_support;
    use crate::window::{CloseOutcome, WindowState};

    #[test]
    fn epub_export_assets_resolve_local_subtitles_and_refuse_escapes() {
        let dir = TempDir::new().expect("temp folder");
        std::fs::write(dir.path().join("en.vtt"), "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHi\n").unwrap();
        std::fs::write(dir.path().join("fr.srt"), "1\n00:00:01,000 --> 00:00:02,000\nSalut\n").unwrap();
        let assets = EpubAssets::for_source(Some(&dir.path().join("notes.md")));
        let vtt = AssetResolver::subtitle(&assets, "./en.vtt").expect("a local WebVTT track");
        assert_eq!(vtt.mime, "text/vtt");
        assert!(vtt.bytes.starts_with(b"WEBVTT"));
        let srt = AssetResolver::subtitle(&assets, "fr.srt").expect("a local SRT track");
        assert_eq!(srt.mime, "application/x-subrip");

        for refused in [
            "",
            "data:text/vtt;base64,V0VCVlRU",
            "https://example.test/en.vtt",
            "/etc/passwd",
            "../outside.vtt",
            "file:///etc/passwd",
            "//server/share/en.vtt",
            r"C:\media\en.vtt",
            "missing.vtt",
        ] {
            assert_eq!(AssetResolver::subtitle(&assets, refused), None, "{refused} must be refused");
        }
        let pasted = EpubAssets::for_source(None);
        assert_eq!(AssetResolver::subtitle(&pasted, "en.vtt"), None, "pasted text has no document folder");
    }

    /// Polls until the active document satisfies `done`.
    ///
    /// Opening a file also queues a folder-listing job for the browser, so a
    /// test that waited for "any mailbox message" could consume `TreeListed`
    /// and inspect a still-loading document. Wait for the load outcome itself.
    fn wait_for_load(state: &mut WindowState, done: impl Fn(&WindowState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(state) {
            assert!(Instant::now() < deadline, "the load job never reported");
            if state.worker().is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            } else {
                let mut tx = rune::Tx::default();
                state.poll(0.0, &mut tx);
            }
        }
    }

    #[test]
    fn generations_are_latest_wins() {
        let mut tracker = GenerationTracker::default();
        let doc = DocumentId(1);
        let first = tracker.begin(doc);
        let second = tracker.begin(doc);

        assert!(!tracker.is_current(doc, first));
        assert!(tracker.is_current(doc, second));
        assert!(!tracker.finish(doc, first), "the older job is dropped");
        assert!(tracker.finish(doc, second), "the newest job applies");
        assert!(tracker.is_empty(), "finishing consumes the generation");
        assert!(!tracker.finish(doc, second), "a duplicate completion changes nothing");
    }

    #[test]
    fn generations_are_independent_per_document() {
        let mut tracker = GenerationTracker::default();
        let first = tracker.begin(DocumentId(1));
        let second = tracker.begin(DocumentId(2));

        assert!(tracker.is_current(DocumentId(1), first));
        assert!(tracker.is_current(DocumentId(2), second));
        tracker.forget(DocumentId(1));
        assert!(!tracker.finish(DocumentId(1), first));
        assert!(tracker.finish(DocumentId(2), second));
    }

    #[test]
    fn a_load_job_reports_a_missing_file() {
        let temp = TempDir::new().unwrap();
        let shared = test_support::shared(&temp);
        let mut state = WindowState::new(shared);
        state.open_path(temp.path().join("missing.md"));

        wait_for_load(&mut state, |state| {
            state
                .active_tab()
                .and_then(|tab| tab.document())
                .is_some_and(|doc| matches!(*doc.status.borrow(), lmdv_core::DocStatus::Error(_)))
        });

        let doc = state.active_tab().and_then(|tab| tab.document()).expect("the file tab");
        assert!(matches!(*doc.status.borrow(), lmdv_core::DocStatus::Error(_)));
        assert!(state.ui.notice.is_some(), "the failure is visible");
    }

    #[test]
    fn a_load_job_fills_the_document_and_records_a_recent() {
        let temp = TempDir::new().unwrap();
        let shared = test_support::shared(&temp);
        let mut file = NamedTempFile::new_in(temp.path()).unwrap();
        file.write_all(b"# Hello\n\nBody text\n").unwrap();
        file.flush().unwrap();

        let mut state = WindowState::new(shared.clone());
        state.open_path(file.path().to_path_buf());
        wait_for_load(&mut state, |state| {
            state
                .active_tab()
                .and_then(|tab| tab.document())
                .is_some_and(|doc| matches!(*doc.status.borrow(), lmdv_core::DocStatus::Ready))
        });

        let doc = state.active_tab().and_then(|tab| tab.document()).expect("the file tab");
        assert_eq!(doc.text().text(), "# Hello\n\nBody text\n");
        assert!(matches!(*doc.status.borrow(), lmdv_core::DocStatus::Ready));
        assert!(!doc.is_dirty(), "a fresh load is the saved base");
        assert_eq!(shared.recents().len(), 1);
    }

    #[test]
    fn a_completion_after_close_is_dropped() {
        let temp = TempDir::new().unwrap();
        let shared = test_support::shared(&temp);
        let mut state = WindowState::new(shared);
        let tab = state.open_synthetic("Note", "text");
        let doc = state.tab(tab).and_then(|tab| tab.document()).cloned().expect("the synthetic doc");
        let generation = state.tracker_begin(doc.id);

        assert_eq!(state.close_tab(tab), CloseOutcome::Closed);
        assert!(!state.tracker_finish(doc.id, generation), "the closed tab's generation is forgotten");
    }

    #[test]
    fn a_parse_job_reports_a_model_with_its_revision() {
        let mailbox = Arc::new(WorkerMailbox::new(WindowId(1)));
        let hub = JobHub::new();
        hub.parse(mailbox.clone(), DocumentId(3), 9, Arc::from("# Hi\n\nBody\n"));

        let deadline = Instant::now() + Duration::from_secs(5);
        while mailbox.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let drained = mailbox.drain();
        let Some(JobMsg::Parsed { doc, revision, result }) = drained.into_iter().next() else {
            panic!("the parse job never reported");
        };
        assert_eq!(doc, DocumentId(3));
        assert_eq!(revision, 9);
        let model = result.expect("the fixture parses");
        assert_eq!(model.revision, 9);
        assert_eq!(model.headings[0].text, "Hi");
    }

    #[test]
    fn an_image_probe_resolves_and_refuses_paths_on_the_worker() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("docs");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.png"), b"not decoded here").unwrap();
        std::fs::write(temp.path().join("secret.png"), b"outside").unwrap();
        let (tx, rx) = channel();
        let hub = JobHub::new();

        hub.probe_image(
            tx.clone(),
            ImageProbeKey { root: root.clone(), source: "a.png".to_owned(), allow_outside: false, url_path: true },
        );
        let answer = rx.recv_timeout(Duration::from_secs(5)).expect("the probe answered");
        assert_eq!(answer.path, Some(root.join("a.png")));

        hub.probe_image(
            tx,
            ImageProbeKey {
                root: root.clone(),
                source: "../secret.png".to_owned(),
                allow_outside: false,
                url_path: true,
            },
        );
        let answer = rx.recv_timeout(Duration::from_secs(5)).expect("the refused probe answered");
        assert_eq!(answer.path, None, "the path policy still refuses files outside the root");
    }

    #[test]
    fn mailbox_drains_in_post_order() {
        let mailbox = Arc::new(WorkerMailbox::new(WindowId(1)));
        mailbox.post(JobMsg::Stored { job: 1, ok: true });
        mailbox.post(JobMsg::Stored { job: 2, ok: false });
        let drained = mailbox.drain();
        assert_eq!(drained.len(), 2);
        assert!(mailbox.is_empty());
    }

    #[test]
    fn an_asset_job_stores_bytes_and_reports_the_markdown_link() {
        let temp = TempDir::new().unwrap();
        let document = temp.path().join("note.md");
        let mailbox = Arc::new(WorkerMailbox::new(WindowId(1)));
        let hub = JobHub::new();
        hub.store_asset(
            mailbox.clone(),
            DocumentId(7),
            2,
            document.clone(),
            "My Picture.png".to_owned(),
            AssetSource::Bytes(b"png".to_vec()),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while mailbox.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let drained = mailbox.drain();
        let Some(JobMsg::AssetStored { doc, tab, result, .. }) = drained.into_iter().next() else {
            panic!("the asset job never reported");
        };
        assert_eq!(doc, DocumentId(7));
        assert_eq!(tab, 2);
        assert_eq!(result.expect("the store succeeds"), "![](assets/mypicture.png)");
        assert_eq!(std::fs::read(temp.path().join("assets/mypicture.png")).unwrap(), b"png");
    }

    /// Waits for one asset job and returns its link.
    fn wait_asset(mailbox: &WorkerMailbox) -> Result<String, String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for message in mailbox.drain() {
                let JobMsg::AssetStored { result, .. } = message else { continue };
                return result;
            }
            assert!(Instant::now() < deadline, "the asset job never reported");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn repeated_asset_jobs_uniquify_names_instead_of_failing() {
        let temp = TempDir::new().unwrap();
        let document = temp.path().join("note.md");
        let mailbox = Arc::new(WorkerMailbox::new(WindowId(1)));
        let hub = JobHub::new();
        for _ in 0..3 {
            hub.store_asset(
                mailbox.clone(),
                DocumentId(7),
                2,
                document.clone(),
                "My Picture.png".to_owned(),
                AssetSource::Bytes(b"png".to_vec()),
            );
            let link = wait_asset(&mailbox).expect("each repeated paste stores a picture");
            assert!(link.starts_with("![](assets/") && link.ends_with(".png)"), "{link}");
        }
        assert_eq!(std::fs::read(temp.path().join("assets/mypicture.png")).unwrap(), b"png");
        assert_eq!(std::fs::read(temp.path().join("assets/mypicture-1.png")).unwrap(), b"png");
        assert_eq!(std::fs::read(temp.path().join("assets/mypicture-2.png")).unwrap(), b"png");
    }

    #[test]
    fn a_cleanup_job_prunes_a_deleted_document_s_assets_and_a_missing_folder_is_a_no_op() {
        let temp = TempDir::new().unwrap();
        let document = temp.path().join("note.md");
        let mailbox = Arc::new(WorkerMailbox::new(WindowId(1)));
        let hub = JobHub::new();

        // Nothing to clean when the folder was never created.
        hub.cleanup_assets(mailbox.clone(), document.clone());
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut cleaned = None;
        while cleaned.is_none() && Instant::now() < deadline {
            for message in mailbox.drain() {
                if let JobMsg::AssetsCleaned { result, .. } = message {
                    cleaned = Some(result);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(cleaned.expect("the cleanup job reported").expect("a missing folder is a no-op"), 0);

        let first = lmdv_io::assets::store_bytes(&document, "gone.png", b"orphan").expect("a loose asset");
        let second = lmdv_io::assets::store_bytes(&document, "orphan.png", b"orphan").expect("another loose asset");
        assert!(first.absolute.exists() && second.absolute.exists());
        hub.cleanup_assets(mailbox.clone(), document);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut cleaned = None;
        while cleaned.is_none() && Instant::now() < deadline {
            for message in mailbox.drain() {
                if let JobMsg::AssetsCleaned { result, .. } = message {
                    cleaned = Some(result);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(cleaned.expect("the cleanup job reported").expect("the cleanup succeeds"), 2);
        assert!(!first.absolute.exists(), "both loose files are pruned with an empty reference set");
        assert!(!second.absolute.exists());
    }

    #[test]
    fn a_watcher_delete_queues_the_document_asset_cleanup() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("gone.md");
        std::fs::write(&path, "before\n").unwrap();
        let loose = lmdv_io::assets::store_bytes(&path, "orphan.png", b"orphan").expect("a loose asset");
        assert!(loose.absolute.exists());

        let mut state = WindowState::new(test_support::shared(&temp));
        state.open_path(path.clone());
        wait_for_load(&mut state, |state| {
            state
                .active_tab()
                .and_then(|tab| tab.document())
                .is_some_and(|doc| matches!(*doc.status.borrow(), lmdv_core::DocStatus::Ready))
        });
        std::fs::remove_file(&path).unwrap();
        assert!(state.apply_file_event(lmdv_io::watch::FileEvent::Removed { path: path.clone() }));

        let deadline = Instant::now() + Duration::from_secs(5);
        while loose.absolute.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!loose.absolute.exists(), "the watcher's delete pruned the loose asset on a worker");
    }

    /// Waits for one spellcheck completion.
    fn wait_spell(mailbox: &SpellMailbox) -> SpellMsg {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut drained = mailbox.drain();
            if let Some(message) = drained.pop() {
                assert!(drained.is_empty(), "one job, one completion");
                return message;
            }
            assert!(Instant::now() < deadline, "the spellcheck job never reported");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_spell_job_discovers_loads_and_checks_off_the_ui_thread() {
        let mailbox = Arc::new(SpellMailbox::new());
        let hub = JobHub::new();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/spell/system");
        hub.discover_spelling(mailbox.clone(), 4, vec![root], vec!["it".to_owned()]);
        let SpellMsg::Discovered { generation, found } = wait_spell(&mailbox) else {
            panic!("the discovery completion");
        };
        assert_eq!(generation, 4);
        let found = found.expect("the Italian fixture");
        assert_eq!(found.language(), "it_IT");

        hub.load_spelling(mailbox.clone(), 5, found.files);
        let SpellMsg::Loaded { generation, result } = wait_spell(&mailbox) else {
            panic!("the load completion");
        };
        assert_eq!(generation, 5);
        let spell = result.expect("the fixture dictionary parses");

        // A slice at a non-zero window start returns whole-source ranges.
        let tab: TabId = 2;
        hub.check_spelling(mailbox.clone(), tab, 9, spell, 10..20, "ciao wrld".to_owned(), false);
        let SpellMsg::Checked { tab: checked, revision, window, whole, ranges, .. } = wait_spell(&mailbox) else {
            panic!("the check completion");
        };
        assert_eq!((checked, revision, window, whole), (tab, 9, 10..20, false));
        assert_eq!(ranges, vec![15..19], "`wrld` is shifted into the source");
    }

    #[test]
    fn a_spell_import_job_copies_the_pair_and_reports_its_stem() {
        let temp = TempDir::new().unwrap();
        let app_data = temp.path().join("data");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/spell/system");
        let mailbox = Arc::new(SpellMailbox::new());
        let hub = JobHub::new();
        hub.import_spelling(mailbox.clone(), app_data.clone(), root.join("en_US.dic"));
        let SpellMsg::DictionaryImported { result } = wait_spell(&mailbox) else {
            panic!("the import completion");
        };
        let imported = result.expect("the fixture pair imports");
        assert_eq!(imported.language, "en_US");
        assert_eq!(imported.aff, app_data.join("dictionaries/en_US.aff"));
        assert_eq!(imported.dic, app_data.join("dictionaries/en_US.dic"));
        assert!(imported.aff.is_file() && imported.dic.is_file());
    }

    #[test]
    fn a_failed_spell_load_reports_itself() {
        let mailbox = Arc::new(SpellMailbox::new());
        let hub = JobHub::new();
        let files = DictionaryFiles {
            language: "xx_XX".to_owned(),
            aff: PathBuf::from("/nonexistent/lmdv/xx_XX.aff"),
            dic: PathBuf::from("/nonexistent/lmdv/xx_XX.dic"),
        };
        hub.load_spelling(mailbox.clone(), 1, files);
        let SpellMsg::Loaded { result, .. } = wait_spell(&mailbox) else { panic!("the load completion") };
        assert!(result.is_err(), "a missing pair is an error, not a panic");
    }

    #[test]
    fn posting_wakes_the_attached_waker() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mailbox = WorkerMailbox::new(WindowId(1));
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        mailbox.attach(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        mailbox.post(JobMsg::Stored { job: 1, ok: true });
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn annotation_sidecar_jobs_round_trip_off_the_ui_thread() {
        use lmdv_io::annotations::ANNOTATION_SCHEMA;

        let temp = TempDir::new().unwrap();
        let sidecar = lmdv_io::annotations::sidecar_path(&temp.path().join("note.md"));
        let mailbox = Arc::new(WorkerMailbox::new(WindowId(1)));
        let hub = JobHub::new();
        let doc = DocumentId(7);

        hub.load_annotations(mailbox.clone(), doc, sidecar.clone());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut missing = false;
        while !missing && std::time::Instant::now() < deadline {
            for message in mailbox.drain() {
                if let JobMsg::AnnotationsLoaded { result, .. } = message {
                    missing = matches!(result, Err(ReadError::NotFound(_)));
                }
            }
            if !missing {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert!(missing, "a missing sidecar reports NotFound, not an error the UI must block on");

        let file = AnnotationFile {
            schema: ANNOTATION_SCHEMA,
            annotations: vec![lmdv_io::annotations::Annotation {
                document: "/notes/note.md".to_owned(),
                block_key: "b1".to_owned(),
                range: 3..9,
                note: "a note".to_owned(),
            }],
        };
        hub.save_annotations(mailbox.clone(), doc, sidecar.clone(), file.clone());
        let mut saved = false;
        while !saved && std::time::Instant::now() < deadline {
            for message in mailbox.drain() {
                if let JobMsg::AnnotationsSaved { result, .. } = message {
                    saved = result.is_ok();
                }
            }
            if !saved {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert!(saved, "the sidecar was written on the worker");

        hub.load_annotations(mailbox.clone(), doc, sidecar);
        let mut loaded = None;
        while loaded.is_none() && std::time::Instant::now() < deadline {
            for message in mailbox.drain() {
                if let JobMsg::AnnotationsLoaded { result, .. } = message {
                    loaded = result.ok();
                }
            }
            if loaded.is_none() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let loaded = loaded.expect("the sidecar read back");
        assert_eq!(loaded.schema, file.schema);
        assert_eq!(loaded.annotations, file.annotations);
    }

    #[test]
    fn an_update_completion_reaches_the_mailbox_without_a_network_call() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mailbox = WorkerMailbox::new(WindowId(1));
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        mailbox.attach(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }));
        mailbox.post(JobMsg::UpdateChecked {
            job: 7,
            result: Ok(Some(("v1.2.3".into(), "https://example.invalid/release".into()))),
        });
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "the worker wakes the app exactly once");

        let drained = mailbox.drain();
        assert!(mailbox.is_empty());
        let JobMsg::UpdateChecked { job, result } = &drained[0] else { panic!("the update completion") };
        assert_eq!(*job, 7);
        assert_eq!(
            result.as_ref().unwrap().as_ref().unwrap(),
            &("v1.2.3".to_owned(), "https://example.invalid/release".to_owned())
        );
    }

    #[test]
    fn an_epub_job_writes_a_real_package_through_the_path_policy() {
        use lmdv_export::ExportOptions;

        let temp = TempDir::new().unwrap();
        let path = temp.path().join("book.epub");
        let spec = crate::share::EpubSpec {
            doc: DocumentId(41),
            source: Arc::from("# Book\n\nOffline text.\n"),
            revision: 1,
            model: None,
            title_base: "Book".to_owned(),
            options: ExportOptions::default(),
            path: path.clone(),
        };

        let outcome = run_epub_export(&spec).expect("the EPUB is written");
        assert_eq!(outcome.path, path);
        assert!(outcome.bytes > 0);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], b"PK", "a ZIP container");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("application/epub+zip"));
        assert!(text.contains("OEBPS/content.opf"), "the OPF is packaged");
    }
}
