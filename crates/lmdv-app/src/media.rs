//! App-owned local media players for the reading surface.
//!
//! `lmdv-render` asks for a player by the source written in a block
//! `<video>`/`<audio>`; this module owns what the app must add: resolution
//! against the document folder under the same path policy links and images use
//! (M-24–M-31, L-15), one cache per document, and the window waker that lets a
//! clip's state change schedule a repaint.
//!
//! Only local relative paths get a player. A scheme, a network spelling, a
//! device path, an absolute path or a `..` that escapes the folder has none, so
//! the renderer keeps its placeholder card and its “Open externally” chip.
//! Resolution is pure path work: no stat, no open, no network, no `std::fs`.
//!
//! On non-Linux targets no player is ever created: Windows and macOS keep that
//! same placeholder. `macos-media` and `web-video` are deliberately not
//! involved. Playback itself needs GStreamer at runtime on Linux; it is never
//! touched here — `rune::Player` only records intent until a frame draws it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use lmdv_render::{MediaKind, MediaResolver};
use rune::{Player, Waker};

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
#[cfg(target_os = "linux")]
fn create_player(path: &Path, kind: MediaKind) -> Option<Player> {
    match kind {
        MediaKind::Video => Some(Player::file(path)),
        MediaKind::Audio => Some(Player::audio(path.to_path_buf())),
        MediaKind::Image | MediaKind::Diagram => None,
    }
}

/// Non-Linux never creates a player; the renderer keeps its placeholder.
#[cfg(not(target_os = "linux"))]
fn create_player(_path: &Path, _kind: MediaKind) -> Option<Player> {
    None
}

/// One document's media players, shared by every clone of this cache.
///
/// The default player type is `rune::Player`, so the production shape is
/// `Rc<RefCell<HashMap<String, rune::Player>>>`, keyed by the resolved absolute
/// path. The type parameter exists only so tests can inject a counting player.
pub struct AppMedia<P = Player> {
    base: PathBuf,
    players: Rc<RefCell<HashMap<String, P>>>,
    factory: PlayerFactory<P>,
    waker: RefCell<Option<Waker>>,
}

impl<P> std::fmt::Debug for AppMedia<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppMedia").field("base", &self.base).field("players", &self.players.borrow().len()).finish()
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
        }
    }

    /// The player for `src`, reusing the one already made for the same file.
    pub(crate) fn resolve(&self, src: &str, kind: MediaKind) -> Option<P> {
        // Windows/macOS keep the placeholder and its Open externally chip.
        if !cfg!(target_os = "linux") || !matches!(kind, MediaKind::Video | MediaKind::Audio) {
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

    /// Attaches `waker` to every cached player and to every player made later.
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
}

impl MediaResolver for AppMedia<Player> {
    fn player(&self, src: &str, kind: MediaKind) -> Option<Player> {
        self.resolve(src, kind)
    }
}
