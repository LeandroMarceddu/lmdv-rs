//! Unit tests for the app-owned media cache.
//!
//! Every player here is a `CountingPlayer` injected through `with_factory`: no
//! test creates a `rune::Player`, opens a file or loads a media backend. Tests
//! that expect a player are Linux-only, matching the app's platform policy.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use lmdv_render::MediaKind;
#[cfg(target_os = "linux")]
use lmdv_render::MediaResolver;
use rune::Waker;

use crate::media::{AppMedia, PlayerOps, resolve_local_src};

fn waker() -> Waker {
    Arc::new(|| {})
}

#[derive(Clone)]
struct CountingPlayer {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    id: usize,
    wakers: Rc<Cell<usize>>,
    pauses: Rc<Cell<usize>>,
    seeks: Rc<RefCell<Vec<f64>>>,
}

impl CountingPlayer {
    fn new(id: usize) -> Self {
        Self {
            id,
            wakers: Rc::new(Cell::new(0)),
            pauses: Rc::new(Cell::new(0)),
            seeks: Rc::new(RefCell::new(Vec::new())),
        }
    }
}

impl PlayerOps for CountingPlayer {
    fn set_waker(&self, _waker: Waker) {
        self.wakers.set(self.wakers.get() + 1);
    }

    fn pause(&self) {
        self.pauses.set(self.pauses.get() + 1);
    }

    fn seek(&self, seconds: f64) {
        self.seeks.borrow_mut().push(seconds);
    }
}

type Asked = Rc<RefCell<Vec<(PathBuf, MediaKind)>>>;

/// Records every `(path, kind)` the cache asks for and hands out numbered players.
fn recorder() -> (Asked, impl Fn(&Path, MediaKind) -> Option<CountingPlayer>) {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let next = Rc::new(Cell::new(0));
    let seen = asked.clone();
    let factory = move |path: &Path, kind: MediaKind| {
        seen.borrow_mut().push((path.to_path_buf(), kind));
        let id = next.get() + 1;
        next.set(id);
        Some(CountingPlayer::new(id))
    };
    (asked, factory)
}

#[test]
fn relative_source_resolves_under_the_document_folder() {
    let dir = tempfile::tempdir().expect("temp folder");
    let base = dir.path();
    let path = resolve_local_src(base, "media/clip.mp4").expect("a local clip");
    assert_eq!(path, base.join("media/clip.mp4"));
    assert_eq!(path, resolve_local_src(base, "./media/./clip.mp4").expect("normalized spelling"));
}

#[test]
fn query_and_fragment_are_not_part_of_the_file_name() {
    let dir = tempfile::tempdir().expect("temp folder");
    let base = dir.path();
    let plain = resolve_local_src(base, "media/clip.mp4").expect("plain source");
    for src in ["media/clip.mp4#t=10", "media/clip.mp4?start=3", "media/clip.mp4?start=3#t=10", "media/clip.mp4#"] {
        assert_eq!(resolve_local_src(base, src).as_deref(), Some(plain.as_path()), "{src}");
    }
}

#[test]
fn percent_escapes_decode_one_layer() {
    let dir = tempfile::tempdir().expect("temp folder");
    let base = dir.path();
    let space = base.join("my clip.mp4");
    assert_eq!(resolve_local_src(base, "my%20clip.mp4").as_deref(), Some(space.as_path()));
    let percent = base.join("100% clip.mp4");
    assert_eq!(resolve_local_src(base, "100%25%20clip.mp4").as_deref(), Some(percent.as_path()));
    // A literal `#` written as `%23` stays in the name; the fragment was split first.
    let hash = base.join("a#b.mp4");
    assert_eq!(resolve_local_src(base, "a%23b.mp4").as_deref(), Some(hash.as_path()));
}

#[test]
fn schemes_network_devices_absolute_paths_and_escapes_are_refused() {
    let dir = tempfile::tempdir().expect("temp folder");
    let base = dir.path();
    for src in [
        "https://example.test/clip.mp4",
        "http://example.test/clip.mp4",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:video/mp4,AAAA",
        "C:\\media\\clip.mp4",
        "//server/share/clip.mp4",
        r"\\server\share\clip.mp4",
        "/etc/passwd",
        "../../outside.mp4",
        "%2F%2Fserver/share/clip.mp4",
        "%2e%2e/outside.mp4",
        "",
    ] {
        assert!(resolve_local_src(base, src).is_none(), "{src} must be refused");
    }
}

#[test]
fn refused_sources_never_reach_the_factory() {
    let dir = tempfile::tempdir().expect("temp folder");
    let (asked, factory) = recorder();
    let media = AppMedia::with_factory(dir.path().to_path_buf(), factory);
    for src in ["https://example.test/clip.mp4", "file:///etc/passwd", "/etc/passwd", "../../x.mp4"] {
        assert!(media.resolve(src, MediaKind::Video).is_none(), "{src}");
    }
    assert!(asked.borrow().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn video_and_audio_reach_the_factory_with_their_kind() {
    let dir = tempfile::tempdir().expect("temp folder");
    let (asked, factory) = recorder();
    let media = AppMedia::with_factory(dir.path().to_path_buf(), factory);
    assert!(media.resolve("media/clip.mp4", MediaKind::Video).is_some());
    assert!(media.resolve("media/song.mp3", MediaKind::Audio).is_some());
    let asked = asked.borrow();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0], (dir.path().join("media/clip.mp4"), MediaKind::Video));
    assert_eq!(asked[1], (dir.path().join("media/song.mp3"), MediaKind::Audio));
}

#[cfg(target_os = "linux")]
#[test]
fn image_and_diagram_kinds_never_make_a_player() {
    let dir = tempfile::tempdir().expect("temp folder");
    let (asked, factory) = recorder();
    let media = AppMedia::with_factory(dir.path().to_path_buf(), factory);
    for kind in [MediaKind::Image, MediaKind::Diagram] {
        assert!(media.resolve("media/clip.mp4", kind).is_none());
    }
    assert!(asked.borrow().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn the_same_file_reuses_one_player() {
    let dir = tempfile::tempdir().expect("temp folder");
    let (asked, factory) = recorder();
    let media = AppMedia::with_factory(dir.path().to_path_buf(), factory);
    let first = media.resolve("media/clip.mp4", MediaKind::Video).expect("a player");
    let second = media.resolve("./media/clip.mp4", MediaKind::Video).expect("a player");
    let third = media.resolve("media/clip.mp4?start=3#t=10", MediaKind::Video).expect("a player");
    assert_eq!(first.id, second.id);
    assert_eq!(first.id, third.id);
    assert_eq!(asked.borrow().len(), 1, "one creation for one resolved file");
}

#[cfg(target_os = "linux")]
#[test]
fn set_waker_hits_each_player_once_and_reaches_later_players() {
    let dir = tempfile::tempdir().expect("temp folder");
    let (_, factory) = recorder();
    let media = AppMedia::with_factory(dir.path().to_path_buf(), factory);
    let first = media.resolve("a.mp4", MediaKind::Video).expect("a player");
    let second = media.resolve("b.mp4", MediaKind::Video).expect("a player");
    media.set_waker(waker());
    assert_eq!(first.wakers.get(), 1);
    assert_eq!(second.wakers.get(), 1);
    let later = media.resolve("c.mp4", MediaKind::Video).expect("a player");
    assert_eq!(later.wakers.get(), 1, "the saved waker reaches a later player");
    assert_eq!(first.wakers.get(), 1, "earlier players are not called again");
    assert_eq!(second.wakers.get(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn release_pauses_and_seeks_every_player() {
    let dir = tempfile::tempdir().expect("temp folder");
    let (_, factory) = recorder();
    let media = AppMedia::with_factory(dir.path().to_path_buf(), factory);
    let first = media.resolve("a.mp4", MediaKind::Video).expect("a player");
    let second = media.resolve("b.mp3", MediaKind::Audio).expect("a player");
    media.release();
    for player in [&first, &second] {
        assert_eq!(player.pauses.get(), 1);
        assert_eq!(&*player.seeks.borrow(), &[0.0]);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn app_media_implements_the_renderer_resolver() {
    // Compile-time proof of the wired interface; no real player is made.
    fn assert_resolver<T: MediaResolver>() {}
    assert_resolver::<AppMedia>();
}

#[cfg(not(target_os = "linux"))]
#[test]
fn non_linux_never_calls_the_factory() {
    let dir = tempfile::tempdir().expect("temp folder");
    let (asked, factory) = recorder();
    let media = AppMedia::with_factory(dir.path().to_path_buf(), factory);
    for kind in [MediaKind::Video, MediaKind::Audio] {
        assert!(media.resolve("media/clip.mp4", kind).is_none());
    }
    assert!(asked.borrow().is_empty(), "no player backend outside Linux");
    media.set_waker(waker());
    media.release();
}
