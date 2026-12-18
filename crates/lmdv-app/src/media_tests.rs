//! Unit tests for the app-owned media cache and subtitle tracks.
//!
//! Every player here is a `CountingPlayer` injected through `with_factory`: no
//! test opens a file or loads a media backend through one. The only real
//! `rune::Player` constructions are the explicit `create_player` construction
//! check, which never plays or draws a clip.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lmdv_render::{MediaKind, MediaResolver, SubtitleTrack};
use rune::Waker;

use crate::media::{AppMedia, PlayerOps, create_player, resolve_local_src};

fn waker() -> Waker {
    Arc::new(|| {})
}

#[derive(Clone)]
struct CountingPlayer {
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

type WakeCount = Arc<AtomicUsize>;
type WakeSignal = Arc<(Mutex<bool>, Condvar)>;

fn counting_waker() -> (Waker, WakeCount, WakeSignal) {
    let count = Arc::new(AtomicUsize::new(0));
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let waker_count = count.clone();
    let waker_signal = signal.clone();
    let waker: Waker = Arc::new(move || {
        waker_count.fetch_add(1, Ordering::SeqCst);
        let (lock, cv) = &*waker_signal;
        if let Ok(mut done) = lock.lock() {
            *done = true;
            cv.notify_all();
        }
    });
    (waker, count, signal)
}

fn reset_signal(signal: &WakeSignal) {
    let (lock, _) = &**signal;
    if let Ok(mut done) = lock.lock() {
        *done = false;
    }
}

fn wait_for_wake(signal: &WakeSignal) {
    let (lock, cv) = &**signal;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut done = lock.lock().unwrap_or_else(|error| error.into_inner());
    while !*done {
        let now = Instant::now();
        assert!(now < deadline, "the subtitle worker never woke the window");
        let (guard, timeout) = cv.wait_timeout(done, deadline - now).unwrap_or_else(|error| error.into_inner());
        done = guard;
        if timeout.timed_out() && !*done {
            break;
        }
    }
    assert!(*done, "the subtitle worker never woke the window");
}

fn subtitle_media() -> (tempfile::TempDir, AppMedia<CountingPlayer>, WakeCount, WakeSignal) {
    let dir = tempfile::tempdir().expect("temp folder");
    let (_, factory) = recorder();
    let media = AppMedia::with_factory(dir.path().to_path_buf(), factory);
    let (waker, count, signal) = counting_waker();
    media.set_waker(waker);
    (dir, media, count, signal)
}

fn track(src: &str, kind: &str, default: bool) -> SubtitleTrack {
    SubtitleTrack { src: src.to_owned(), kind: kind.to_owned(), language: String::new(), label: String::new(), default }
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

#[test]
fn app_media_implements_the_renderer_resolver() {
    // Compile-time proof of the wired interface; no real player is made.
    fn assert_resolver<T: MediaResolver>() {}
    assert_resolver::<AppMedia>();
}

#[test]
fn create_player_returns_a_player_on_the_current_platform() {
    let dir = tempfile::tempdir().expect("temp folder");
    let path = dir.path().join("clip.mp4");
    for kind in [MediaKind::Video, MediaKind::Audio] {
        assert!(create_player(&path, kind).is_some(), "{kind:?} constructs a player on this platform");
    }
    for kind in [MediaKind::Image, MediaKind::Diagram] {
        assert!(create_player(&path, kind).is_none());
    }
}

#[test]
fn subtitle_default_track_wins_and_other_kinds_are_ignored() {
    let (dir, media, _wakes, signal) = subtitle_media();
    fs::write(dir.path().join("default.vtt"), "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nDefault cue\n")
        .expect("write vtt");
    // `other.vtt` intentionally does not exist: picking it would fail and show no cue.
    let tracks = [
        track("meta.vtt", "metadata", true),
        track("default.vtt", "captions", true),
        track("other.vtt", "subtitles", false),
    ];
    media.update_subtitle_tracks("./clip.mp4", &tracks);
    assert_eq!(media.subtitle_spawn_count(), 1, "only the selected track is loaded");
    wait_for_wake(&signal);
    assert!(media.active_subtitle_lines("./clip.mp4", 0.999).is_empty());
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 1.0), ["Default cue"]);
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 2.5), ["Default cue"]);
    assert!(media.active_subtitle_lines("./clip.mp4", 3.0).is_empty());
}

#[test]
fn subtitle_cues_carry_inline_styles_and_cue_settings() {
    let (dir, media, _wakes, signal) = subtitle_media();
    fs::write(
        dir.path().join("styled.vtt"),
        "WEBVTT\n\n00:00:01.000 --> 00:00:03.000 align:end line:top position:20% size:70%\n<b>Bold</b> <i>it</i>\n",
    )
    .expect("write vtt");
    media.update_subtitle_tracks("./clip.mp4", &[track("styled.vtt", "subtitles", true)]);
    wait_for_wake(&signal);
    let cues = media.active_subtitle_cues("./clip.mp4", 2.0);
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].text, "Bold it");
    assert_eq!(cues[0].align, lmdv_render::SubtitleAlign::Right);
    assert_eq!(cues[0].line_percent, Some(0.0));
    assert_eq!(cues[0].position_percent, Some(20.0));
    assert_eq!(cues[0].size_percent, Some(70.0));
    assert_eq!(
        cues[0].spans,
        vec![
            lmdv_render::SubtitleSpan { range: 0..4, style: lmdv_render::SubtitleStyle::Bold },
            lmdv_render::SubtitleSpan { range: 5..7, style: lmdv_render::SubtitleStyle::Italic },
        ]
    );
}

#[test]
fn subtitle_first_eligible_track_wins_without_a_default() {
    let (dir, media, _wakes, signal) = subtitle_media();
    fs::write(dir.path().join("first.vtt"), "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nFirst\n").expect("write first");
    fs::write(dir.path().join("second.vtt"), "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nSecond\n")
        .expect("write second");
    let tracks = [
        track("meta.vtt", "descriptions", true),
        track("first.vtt", "captions", false),
        track("second.vtt", "subtitles", false),
    ];
    media.update_subtitle_tracks("./clip.mp4", &tracks);
    assert_eq!(media.subtitle_spawn_count(), 1);
    wait_for_wake(&signal);
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 0.5), ["First"]);
}

#[test]
fn subtitle_track_selection_switches_tracks_and_refuses_invalid_picks() {
    let (dir, media, _wakes, signal) = subtitle_media();
    fs::write(dir.path().join("en.vtt"), "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nHello\n").expect("write en");
    fs::write(dir.path().join("meta.vtt"), "WEBVTT\n").expect("write meta");
    fs::write(dir.path().join("fr.vtt"), "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nBonjour\n").expect("write fr");
    let tracks =
        [track("en.vtt", "subtitles", true), track("meta.vtt", "metadata", false), track("fr.vtt", "captions", false)];
    media.update_subtitle_tracks("./clip.mp4", &tracks);
    wait_for_wake(&signal);
    assert_eq!(media.selected_subtitle_track_index("./clip.mp4"), Some(0), "the default track is active");
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 0.5), ["Hello"]);

    reset_signal(&signal);
    assert!(media.select_subtitle_track("./clip.mp4", 2), "a local caption track can be picked");
    wait_for_wake(&signal);
    assert_eq!(media.selected_subtitle_track_index("./clip.mp4"), Some(2));
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 0.5), ["Bonjour"]);
    assert!(!media.select_subtitle_track("./clip.mp4", 2), "picking the active track is a no-op");
    assert!(!media.select_subtitle_track("./clip.mp4", 1), "metadata is not a subtitle track");
    assert!(!media.select_subtitle_track("./clip.mp4", 9), "an out-of-range track is refused");

    reset_signal(&signal);
    media.update_subtitle_tracks("./clip.mp4", &[track("en.vtt", "subtitles", true)]);
    wait_for_wake(&signal);
    assert_eq!(
        media.selected_subtitle_track_index("./clip.mp4"),
        Some(0),
        "a stale selection falls back to the remaining track"
    );
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 0.5), ["Hello"]);
}

#[test]
fn subtitle_tracks_are_local_only_and_remote_defaults_fall_back() {
    let (dir, media, _wakes, signal) = subtitle_media();
    fs::write(dir.path().join("local.vtt"), "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nLocal\n").expect("write local");
    let tracks = [
        track("https://example.test/en.vtt", "subtitles", true),
        track("/etc/passwd", "subtitles", true),
        track("../outside.vtt", "subtitles", true),
        track("file:///etc/passwd", "subtitles", true),
        track("data:text/vtt,WEBVTT", "subtitles", true),
        track("local.vtt", "subtitles", false),
    ];
    media.update_subtitle_tracks("./clip.mp4", &tracks);
    assert_eq!(media.subtitle_spawn_count(), 1, "a non-local default is skipped for the local track");
    wait_for_wake(&signal);
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 0.5), ["Local"]);

    let (_, refused, refused_wakes, _) = subtitle_media();
    let only_remote = [
        track("https://example.test/en.vtt", "subtitles", true),
        track("/etc/passwd", "captions", true),
        track("../outside.vtt", "subtitles", false),
        track("data:text/vtt,WEBVTT", "subtitles", false),
        track("meta.vtt", "metadata", true),
    ];
    refused.update_subtitle_tracks("./clip.mp4", &only_remote);
    assert_eq!(refused.subtitle_spawn_count(), 0, "non-local and non-subtitle tracks never load");
    assert_eq!(refused_wakes.load(Ordering::SeqCst), 0);
    assert!(refused.active_subtitle_lines("./clip.mp4", 0.0).is_empty());
}

#[test]
fn lazy_subtitle_load_wakes_once_and_caches_the_parsed_track() {
    let (dir, media, wakes, signal) = subtitle_media();
    let path = dir.path().join("en.vtt");
    fs::write(&path, "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nHello\n").expect("write vtt");
    let tracks = [track("en.vtt", "subtitles", true)];
    assert!(media.active_subtitle_lines("./clip.mp4", 0.5).is_empty(), "no track is loaded before a request");

    media.update_subtitle_tracks("./clip.mp4", &tracks);
    assert_eq!(media.subtitle_spawn_count(), 1);
    media.update_subtitle_tracks("./clip.mp4", &tracks);
    media.update_subtitle_tracks("./clip.mp4", &tracks);
    assert_eq!(media.subtitle_spawn_count(), 1, "repeated frames while loading spawn no duplicate worker");
    wait_for_wake(&signal);
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 0.5), ["Hello"]);
    assert_eq!(wakes.load(Ordering::SeqCst), 1, "the worker woke the window once");

    // Rewriting the file must not be re-read while the selected path is cached.
    fs::write(&path, "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nChanged\n").expect("rewrite vtt");
    media.update_subtitle_tracks("./clip.mp4", &tracks);
    assert_eq!(media.subtitle_spawn_count(), 1, "a cached track is not spawned again");
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 0.5), ["Hello"]);

    // Selecting a different local track starts one new load and replaces the cues.
    fs::write(dir.path().join("fr.vtt"), "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nBonjour\n").expect("write fr");
    reset_signal(&signal);
    media.update_subtitle_tracks("./clip.mp4", &[track("fr.vtt", "captions", true)]);
    assert_eq!(media.subtitle_spawn_count(), 2);
    wait_for_wake(&signal);
    assert_eq!(media.active_subtitle_lines("./clip.mp4", 0.5), ["Bonjour"]);
}

#[test]
fn missing_invalid_and_oversized_tracks_fail_silently_without_respawning() {
    let (dir, media, _wakes, signal) = subtitle_media();
    let missing = [track("missing.vtt", "subtitles", true)];
    media.update_subtitle_tracks("./clip.mp4", &missing);
    assert_eq!(media.subtitle_spawn_count(), 1);
    wait_for_wake(&signal);
    assert!(media.active_subtitle_lines("./clip.mp4", 0.5).is_empty());
    media.update_subtitle_tracks("./clip.mp4", &missing);
    assert_eq!(media.subtitle_spawn_count(), 1, "a failed path is not respawned every frame");

    fs::write(dir.path().join("invalid.vtt"), "this is not a subtitle file").expect("write invalid");
    reset_signal(&signal);
    media.update_subtitle_tracks("./clip.mp4", &[track("invalid.vtt", "subtitles", true)]);
    assert_eq!(media.subtitle_spawn_count(), 2);
    wait_for_wake(&signal);
    assert!(media.active_subtitle_lines("./clip.mp4", 0.5).is_empty());
    media.update_subtitle_tracks("./clip.mp4", &[track("invalid.vtt", "subtitles", true)]);
    assert_eq!(media.subtitle_spawn_count(), 2);

    let big = dir.path().join("big.vtt");
    fs::File::create(&big).expect("create big").set_len(2 * 1024 * 1024 + 1).expect("size big");
    reset_signal(&signal);
    media.update_subtitle_tracks("./clip.mp4", &[track("big.vtt", "subtitles", true)]);
    assert_eq!(media.subtitle_spawn_count(), 3);
    wait_for_wake(&signal);
    assert!(media.active_subtitle_lines("./clip.mp4", 0.5).is_empty());
    media.update_subtitle_tracks("./clip.mp4", &[track("big.vtt", "subtitles", true)]);
    assert_eq!(media.subtitle_spawn_count(), 3);
}
