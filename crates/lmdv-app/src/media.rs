//! App-owned local media players and subtitle tracks for the reading surface.
//!
//! `lmdv-render` asks for a player by the source written in a block
//! `<video>`/`<audio>`; this module owns what the app must add: resolution
//! against the document folder under the same path policy links and images use
//! (M-24–M-31, L-15), one cache per document, and the window waker that lets a
//! clip's state change schedule a repaint. Local `<track>` subtitles and
//! captions are selected locally, loaded off the UI thread and cached per media
//! source (M-28), with WebVTT and SRT parsing in [`subtitles`].
//!
//! Only local relative paths get a player or a subtitle load. A scheme, a
//! network spelling, a device path, an absolute path or a `..` that escapes the
//! folder is refused, so the renderer keeps its placeholder card and its “Open
//! externally” chip. Player resolution is pure path work: no stat, no open, no
//! network, no `std::fs`. Subtitle workers read through
//! [`lmdv_io::PathPolicy::read_asset`] with a 2 MiB cap and never touch the UI
//! thread.
//!
//! Players are created on Linux, Windows and macOS through Rune's media
//! features (`macos-media`, `windows-media`; GStreamer at runtime on Linux,
//! Media Foundation/WASAPI on Windows, AVFoundation on macOS). `rune::Player`
//! only records intent until a frame draws it; Windows/macOS playback runtime
//! verification remains manual.

mod subtitles;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};

use lmdv_render::{MediaKind, MediaResolver, SubtitleCue, SubtitleTrack};
use rune::{Player, Waker};

use self::subtitles::ParsedTrack;

/// The player operations the cache performs on teardown and setup.
///
/// `rune::Player` is the real implementation. Tests inject a counting player
/// through [`AppMedia::with_factory`], so they exercise the cache and its
/// control flow without creating a media backend (or needing GStreamer).
pub trait PlayerOps: Clone {
    /// Attaches the window waker so a state change schedules a repaint.
    fn set_waker(&self, waker: Waker);
    /// Stops playback from advancing.
    fn pause(&self);
    /// Rewinds to the beginning.
    fn seek(&self, seconds: f64);
}

impl PlayerOps for Player {
    fn set_waker(&self, waker: Waker) {
        Player::set_waker(self, waker);
    }

    fn pause(&self) {
        Player::pause(self);
    }

    fn seek(&self, seconds: f64) {
        Player::seek(self, seconds);
    }
}

/// The injectable player factory: `None` means no player for this source.
type PlayerFactory<P> = Box<dyn Fn(&Path, MediaKind) -> Option<P>>;

/// Whether `src` is a relative local spelling, before it becomes a path.
///
/// The scheme and drive rules mirror `links::classify_link` (L-02, M-31): an
/// `http:`/`https:`/`file:`/script URL and a single-letter drive prefix are not
/// document-relative files. The network spelling check is the same pure helper
/// the link policy uses (M-30/L-10).
fn is_relative_local(src: &str) -> bool {
    if crate::links::is_network_spelling(src) || src.starts_with('\\') {
        return false;
    }
    if let Some((scheme, _)) = src.split_once(':') {
        // `C:x` is a drive-relative device spelling, not a URL scheme (M-31).
        if scheme.len() == 1 && scheme.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return false;
        }
        if scheme.chars().next().is_some_and(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return false;
        }
    }
    true
}

/// Resolves a block media source to a local path under `base`, or `None`.
///
/// Query and fragment are source hints, not file-name parts (M-24); splitting
/// them before decoding keeps `%23` in a name distinct from `#section` (L-15).
/// One layer of percent escapes is decoded, then the result is normalized
/// lexically and confined to `base`, so neither an absolute root nor a `..`
/// chain can reach outside the document folder.
pub(crate) fn resolve_local_src(base: &Path, src: &str) -> Option<PathBuf> {
    let (path, _fragment) = lmdv_md::url_path_and_fragment(src);
    if path.is_empty() || !is_relative_local(path) {
        return None;
    }
    let decoded = lmdv_md::decode_url_path(path);
    let decoded = decoded.as_ref();
    if decoded.is_empty() || !is_relative_local(decoded) {
        return None;
    }
    let spelling = Path::new(decoded);
    if spelling.components().any(|part| matches!(part, Component::RootDir | Component::Prefix(_))) {
        return None;
    }
    let root = lmdv_io::absolute_lexical(base);
    let joined = lmdv_io::absolute_lexical(&root.join(spelling));
    joined.starts_with(&root).then_some(joined)
}

/// Creates the real player for an already-checked local path.
///
/// Rune's `macos-media` and `windows-media` features back the same
/// `Player::file`/`Player::audio` constructors as Linux; constructing a player
/// records its source and intent until a frame draws it. Unsupported stills
/// kinds make no player.
pub(crate) fn create_player(path: &Path, kind: MediaKind) -> Option<Player> {
    match kind {
        MediaKind::Video => Some(Player::file(path)),
        MediaKind::Audio => Some(Player::audio(path.to_path_buf())),
        MediaKind::Image | MediaKind::Diagram => None,
    }
}

/// One finished subtitle load sent from a worker to the UI cache.
struct SubtitleLoad {
    path: PathBuf,
    track: Option<ParsedTrack>,
}

/// The load state of one media source's selected subtitle track.
enum TrackState {
    /// A worker owns the read/parse and will answer on `rx` then wake.
    Loading { rx: Receiver<SubtitleLoad> },
    /// Parsed cues ready for active-cue selection.
    Loaded(ParsedTrack),
    /// Missing, unreadable, invalid or caps exceeded: ignored silently.
    Failed,
}

struct TrackEntry {
    path: PathBuf,
    state: TrackState,
}

/// Parsed tracks keyed by the media element's source spelling.
#[derive(Default)]
struct SubtitleCache {
    entries: HashMap<String, TrackEntry>,
}

impl SubtitleCache {
    /// Collects finished worker answers. The worker's waker already scheduled
    /// the frame that calls this; a loading entry drains once no more frames
    /// are needed.
    fn drain(&mut self) {
        for entry in self.entries.values_mut() {
            let state = std::mem::replace(&mut entry.state, TrackState::Failed);
            let next = match state {
                TrackState::Loading { rx } => match rx.try_recv() {
                    Ok(load) => {
                        if load.path != entry.path {
                            TrackState::Failed
                        } else {
                            load.track.map_or(TrackState::Failed, TrackState::Loaded)
                        }
                    }
                    Err(TryRecvError::Empty) => TrackState::Loading { rx },
                    Err(TryRecvError::Disconnected) => TrackState::Failed,
                },
                other => other,
            };
            entry.state = next;
        }
    }
}

/// One document's media players and subtitle tracks, shared by every clone of
/// this cache.
///
/// The default player type is `rune::Player`, so the production shape is
/// `Rc<RefCell<HashMap<String, rune::Player>>>`, keyed by the resolved absolute
/// path. The type parameter exists only so tests can inject a counting player.
pub struct AppMedia<P = Player> {
    base: PathBuf,
    players: Rc<RefCell<HashMap<String, P>>>,
    factory: PlayerFactory<P>,
    waker: RefCell<Option<Waker>>,
    subtitles: RefCell<SubtitleCache>,
    /// The `<track>` list most recently supplied per media source, so a
    /// track-selector click can resolve the chosen raw index.
    subtitle_tracks: RefCell<HashMap<String, Vec<SubtitleTrack>>>,
    /// The raw track index chosen by the user per media source, when set.
    selected_tracks: RefCell<HashMap<String, usize>>,
    /// The effective raw track index loaded per media source.
    active_tracks: RefCell<HashMap<String, usize>>,
    #[cfg(test)]
    subtitle_spawns: std::cell::Cell<usize>,
}

impl<P> std::fmt::Debug for AppMedia<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppMedia")
            .field("base", &self.base)
            .field("players", &self.players.borrow().len())
            .field("subtitles", &self.subtitles.borrow().entries.len())
            .finish()
    }
}

impl AppMedia<Player> {
    /// A cache for media sources under `base`, the document's folder.
    pub fn new(base: PathBuf) -> Self {
        Self::with_factory(base, create_player)
    }
}

impl<P: PlayerOps + 'static> AppMedia<P> {
    /// A cache whose players come from `factory` instead of Rune.
    ///
    /// The factory only ever sees paths already confined to `base`. Tests use
    /// it to count creations and observe waker/pause/seek calls without a media
    /// backend; production uses [`Self::new`].
    pub fn with_factory(base: PathBuf, factory: impl Fn(&Path, MediaKind) -> Option<P> + 'static) -> Self {
        Self {
            base,
            players: Rc::new(RefCell::new(HashMap::new())),
            factory: Box::new(factory),
            waker: RefCell::new(None),
            subtitles: RefCell::new(SubtitleCache::default()),
            subtitle_tracks: RefCell::new(HashMap::new()),
            selected_tracks: RefCell::new(HashMap::new()),
            active_tracks: RefCell::new(HashMap::new()),
            #[cfg(test)]
            subtitle_spawns: std::cell::Cell::new(0),
        }
    }

    /// The player for `src`, reusing the one already made for the same file.
    pub(crate) fn resolve(&self, src: &str, kind: MediaKind) -> Option<P> {
        if !matches!(kind, MediaKind::Video | MediaKind::Audio) {
            return None;
        }
        let path = resolve_local_src(&self.base, src)?;
        let key = path.to_string_lossy().into_owned();
        if let Some(player) = self.players.borrow().get(&key) {
            return Some(player.clone());
        }
        let player = (self.factory)(&path, kind)?;
        if let Some(waker) = self.waker.borrow().as_ref() {
            player.set_waker(waker.clone());
        }
        self.players.borrow_mut().insert(key, player.clone());
        Some(player)
    }

    /// Attaches `waker` to every cached player and to every player made later;
    /// subtitle workers also capture it when a load starts.
    pub fn set_waker(&self, waker: Waker) {
        *self.waker.borrow_mut() = Some(waker.clone());
        for player in self.players.borrow().values() {
            player.set_waker(waker.clone());
        }
    }

    /// Pauses every cached player and rewinds it to zero for teardown.
    ///
    /// Players are freed when the last clone (this cache and every element
    /// showing the clip) is dropped; there is no separate stop operation.
    pub fn release(&self) {
        for player in self.players.borrow().values() {
            player.pause();
            player.seek(0.0);
        }
    }

    /// Starts loading the selected local track for `media_src` when it is not
    /// already cached or in flight. Called by the renderer each frame.
    ///
    /// Selection prefers a `default` subtitle/caption track, else the first
    /// eligible one; non-local sources and other kinds are ignored. A source
    /// whose path already failed is not retried every frame, and a loaded
    /// track is never re-read while its path is selected.
    pub(crate) fn update_subtitle_tracks(&self, media_src: &str, tracks: &[SubtitleTrack]) {
        {
            let mut known = self.subtitle_tracks.borrow_mut();
            if tracks.is_empty() {
                known.remove(media_src);
            } else if known.get(media_src).map(Vec::as_slice) != Some(tracks) {
                known.insert(media_src.to_owned(), tracks.to_vec());
            }
        }
        let eligible: Vec<(usize, PathBuf)> = tracks
            .iter()
            .enumerate()
            .filter_map(|(index, track)| subtitles::resolve_track(&self.base, track).map(|path| (index, path)))
            .collect();
        let mut cache = self.subtitles.borrow_mut();
        cache.drain();
        if eligible.is_empty() {
            cache.entries.remove(media_src);
            self.active_tracks.borrow_mut().remove(media_src);
            return;
        }
        let preferred = self.selected_tracks.borrow().get(media_src).copied();
        let chosen = preferred
            .filter(|index| eligible.iter().any(|(candidate, _)| candidate == index))
            .or_else(|| {
                eligible
                    .iter()
                    .find(|(index, _)| tracks.get(*index).is_some_and(|track| track.default))
                    .map(|(index, _)| *index)
            })
            .unwrap_or(eligible[0].0);
        let Some(path) = eligible.iter().find_map(|(index, path)| (*index == chosen).then_some(path.clone())) else {
            return;
        };
        self.active_tracks.borrow_mut().insert(media_src.to_owned(), chosen);
        if cache.entries.get(media_src).is_some_and(|entry| entry.path == path) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        cache
            .entries
            .insert(media_src.to_owned(), TrackEntry { path: path.clone(), state: TrackState::Loading { rx } });
        let base = self.base.clone();
        let worker_path = path.clone();
        let waker = self.waker.borrow().clone();
        #[cfg(test)]
        self.subtitle_spawns.set(self.subtitle_spawns.get() + 1);
        let spawned = rune::task::spawn("lmdv-subtitle-load", move || {
            let track = subtitles::read_and_parse(&base, &worker_path);
            let loaded = SubtitleLoad { path: worker_path, track };
            if tx.send(loaded).is_ok()
                && let Some(waker) = waker
            {
                waker();
            }
        });
        if spawned.is_err()
            && let Some(entry) = cache.entries.get_mut(media_src)
        {
            entry.state = TrackState::Failed;
        }
    }

    /// The active cue texts for `media_src` at `time_secs`, draining a
    /// finished worker load first; empty while loading, failed or between cues.
    pub(crate) fn active_subtitle_lines(&self, media_src: &str, time_secs: f64) -> Vec<String> {
        self.active_subtitle_cues(media_src, time_secs).into_iter().map(|cue| cue.text).collect()
    }

    /// The active styled subtitle cues for `media_src` at `time_secs`.
    pub(crate) fn active_subtitle_cues(&self, media_src: &str, time_secs: f64) -> Vec<SubtitleCue> {
        let mut cache = self.subtitles.borrow_mut();
        cache.drain();
        cache.entries.get(media_src).map_or_else(Vec::new, |entry| match &entry.state {
            TrackState::Loaded(track) => track.active_cues(time_secs),
            TrackState::Loading { .. } | TrackState::Failed => Vec::new(),
        })
    }

    /// The effective raw index of the subtitle/caption track currently active
    /// for `media_src`, when known.
    pub(crate) fn selected_subtitle_track_index(&self, media_src: &str) -> Option<usize> {
        self.active_tracks.borrow().get(media_src).copied()
    }

    /// Selects raw track `index` (into the track list most recently supplied
    /// for `media_src`) when that track is local and subtitle/caption kind.
    /// Returns true when the selection changed and a new load started.
    pub(crate) fn select_subtitle_track(&self, media_src: &str, index: usize) -> bool {
        let Some(tracks) = self.subtitle_tracks.borrow().get(media_src).cloned() else {
            return false;
        };
        let Some(track) = tracks.get(index) else {
            return false;
        };
        if subtitles::resolve_track(&self.base, track).is_none() {
            return false;
        }
        if self.active_tracks.borrow().get(media_src).copied() == Some(index) {
            return false;
        }
        self.selected_tracks.borrow_mut().insert(media_src.to_owned(), index);
        self.update_subtitle_tracks(media_src, &tracks);
        true
    }
}

#[cfg(test)]
impl<P: PlayerOps + 'static> AppMedia<P> {
    /// How many subtitle worker loads this cache has attempted.
    pub(crate) fn subtitle_spawn_count(&self) -> usize {
        self.subtitle_spawns.get()
    }
}

impl MediaResolver for AppMedia<Player> {
    fn player(&self, src: &str, kind: MediaKind) -> Option<Player> {
        self.resolve(src, kind)
    }

    fn set_subtitle_tracks(&self, media_src: &str, tracks: &[SubtitleTrack]) {
        self.update_subtitle_tracks(media_src, tracks);
    }

    fn active_subtitle(&self, media_src: &str, time_secs: f64) -> Vec<String> {
        self.active_subtitle_lines(media_src, time_secs)
    }

    fn active_subtitle_cues(&self, media_src: &str, time_secs: f64) -> Vec<SubtitleCue> {
        self.active_subtitle_cues(media_src, time_secs)
    }

    fn selected_subtitle_track(&self, media_src: &str) -> Option<usize> {
        self.selected_subtitle_track_index(media_src)
    }
}
