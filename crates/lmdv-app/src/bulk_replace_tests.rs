//! OI-249: bulk find/replace matcher, bounded preview, conflict/dirty skips,
//! EOL/BOM policy, open-buffer updates and the dialog tree proof.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lmdv_core::{DocStatus, Eol};
use lmdv_edit::FindOptions;
use rune::Tx;
use tempfile::TempDir;

use crate::bulk_replace::{
    BulkLimits, BulkSkipReason, BulkWriteOutcome, BulkWriteTarget, MAX_BULK_FILE_BYTES, MAX_BULK_FILES,
    MAX_BULK_MATCHES, MAX_BULK_TOTAL_BYTES, preserve_case, rewrite, scan_folder, write_targets,
};
use crate::test_support;
use crate::window::{Tab, WindowState};

fn window(temp: &TempDir) -> WindowState {
    WindowState::new(test_support::shared(temp))
}

fn poll_until(state: &mut WindowState, what: &str, mut done: impl FnMut(&WindowState) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut tx = Tx::default();
    while !done(state) {
        assert!(Instant::now() < deadline, "{what} never happened");
        state.poll(0.0, &mut tx);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ready(state: &WindowState) -> bool {
    state.active_tab().and_then(Tab::document).is_some_and(|doc| matches!(*doc.status.borrow(), DocStatus::Ready))
}

fn open_file(state: &mut WindowState, path: PathBuf) {
    state.open_path(path);
    poll_until(state, "the document load", ready);
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) -> PathBuf {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

fn notice_text(state: &WindowState) -> String {
    state.ui.notice.as_ref().map(|notice| notice.text.clone()).unwrap_or_default()
}

fn setup_window(temp: &TempDir, root: &Path) -> WindowState {
    let mut state = window(temp);
    state.browser.root = Some(lmdv_io::absolute_lexical(root));
    state.open_bulk_replace_dialog();
    state
}

fn preview(state: &mut WindowState, query: &str, replacement: &str) {
    state.bulk_query.replace_text(query);
    state.bulk_replace.replace_text(replacement);
    state.start_bulk_preview();
    poll_until(state, "the bulk preview", |state| state.bulk.preview.is_some() || state.bulk.error.is_some());
    assert_eq!(state.bulk.error, None, "the preview reported an unexpected error");
}

fn replace_and_wait(state: &mut WindowState) {
    state.start_bulk_replace();
    poll_until(state, "bulk replace to finish and refresh", |state| {
        state.bulk.report.is_some() && !state.bulk.writing && !state.bulk.scanning
    });
}

#[test]
fn pure_matcher_reuses_editor_options_and_preserves_case() {
    assert_eq!(preserve_case("foo", "bar"), "bar");
    assert_eq!(preserve_case("Foo", "bar"), "Bar");
    assert_eq!(preserve_case("FOO", "bar"), "BAR");
    assert_eq!(preserve_case("fOo", "bar"), "bar", "mixed case is left as typed");
    assert_eq!(preserve_case("123", "bar"), "bar", "letterless matches do not change case");
    assert_eq!(preserve_case("Cat", "bAz qux"), "Baz qux");

    let opts = FindOptions::default();
    let result = rewrite("The cat sat. CAT Cat cat.", "cat", "dog", &opts);
    assert_eq!(result.text, "The dog sat. DOG Dog dog.");
    assert_eq!(result.hits.len(), 4);
    assert_eq!(result.hits[0].line, 1);
    assert_eq!(result.hits[0].old, "cat");
    assert!(result.hits[0].old_snippet.contains("The cat sat."));
    assert!(result.hits[0].new_snippet.contains("The dog sat."));

    let lines = rewrite("one\ntwo CAT\nthree cat\n", "cat", "dog", &opts);
    assert_eq!(lines.hits[0].line, 2);
    assert_eq!(lines.hits[1].line, 3);
    assert_eq!(lines.text, "one\ntwo DOG\nthree dog\n");

    let case_sensitive = FindOptions { case_sensitive: true, ..FindOptions::default() };
    assert_eq!(rewrite("Cat cat CAT", "cat", "dog", &case_sensitive).text, "Cat dog CAT");

    let whole = FindOptions { whole_word: true, ..FindOptions::default() };
    assert_eq!(rewrite("cat scatter cat.", "cat", "dog", &whole).text, "dog scatter dog.");

    let regex = FindOptions { case_sensitive: true, regex: true, ..FindOptions::default() };
    let regex_result = rewrite("cat12 and cat3, dog4", r"cat\d+", "x", &regex);
    assert_eq!(regex_result.text, "x and x, dog4");
    assert_eq!(regex_result.hits.len(), 2);

    let swapped = rewrite("first second", r"(\w+) (\w+)", "$2 $1", &regex);
    assert_eq!(swapped.text, "second first", "regex captures expand in the replacement");
    assert_eq!(swapped.hits.len(), 1);

    let invalid = FindOptions { regex: true, ..FindOptions::default() };
    assert!(lmdv_edit::find_error("(", &invalid).is_some());
    assert_eq!(rewrite("a(b", "(", "x", &invalid).text, "a(b");
}

#[test]
fn command_only_exists_when_a_folder_root_exists() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    assert!(state.browser.root().is_none());
    let mut tx = Tx::default();
    assert!(!state.run_command("edit.bulk-replace", &mut tx), "no root, no command");
    assert!(!state.bulk_dialog_open());

    let root = temp.path().join("docs");
    std::fs::create_dir_all(&root).unwrap();
    state.browser.root = Some(lmdv_io::absolute_lexical(&root));
    assert!(state.run_command("edit.bulk-replace", &mut tx));
    assert!(state.bulk_dialog_open());
    assert_eq!(state.bulk.root.as_deref(), Some(lmdv_io::absolute_lexical(&root).as_path()));
}

#[test]
fn invalid_regex_reports_an_error_without_scanning_or_writing() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let file = write(&root.join("note.md"), "alpha beta\n");
    let before = std::fs::read(&file).unwrap();
    let mut state = setup_window(&temp, &root);
    state.bulk_query.replace_text("(");
    state.bulk_replace.replace_text("x");
    state.bulk.options.regex = true;
    state.start_bulk_preview();
    assert!(state.bulk.preview.is_none(), "no preview is produced for an invalid regex");
    assert!(state.bulk.preview_job.is_none(), "no scan job is started for an invalid regex");
    assert!(!state.bulk.scanning);
    let error = state.bulk.error.clone().expect("the invalid regex error is shown");
    assert!(error.contains("Invalid regular expression"), "{error}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert!(
        scan_folder(&root, "(", "x", &FindOptions { regex: true, ..FindOptions::default() }, &BulkLimits::default())
            .is_err()
    );
}

#[test]
fn preview_groups_matches_and_never_writes_until_replace_all() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let notes = write(&root.join("notes.md"), "# Notes\n\nThe quick brown fox.\nAnother quick note.\n");
    let nested = write(&root.join("nested/deeper.md"), "A quick example.\n");
    write(&root.join(".hidden/secret.md"), "quick\n");
    write(&root.join("assets/pic.md"), "quick\n");
    write(&root.join("build/out.md"), "quick\n");
    write(&root.join("l1/l2/l3/l4/too-deep.md"), "quick\n");
    write(&root.join("notes.txt"), "quick\n");
    let notes_before = std::fs::read(&notes).unwrap();
    let nested_before = std::fs::read(&nested).unwrap();

    let mut state = setup_window(&temp, &root);
    preview(&mut state, "quick", "fast");
    let preview = state.bulk.preview.clone().expect("preview");
    assert_eq!(preview.files.len(), 2, "only the bounded Markdown files match");
    assert_eq!(preview.total_matches, 3);
    assert_eq!(preview.files[0].relative, "nested/deeper.md");
    assert_eq!(preview.files[1].relative, "notes.md");
    assert_eq!(preview.files[1].matches.len(), 2);
    assert_eq!(preview.files[1].matches[0].line, 3);
    assert!(preview.files[1].matches[0].old_snippet.contains("quick"));
    assert!(preview.files[1].matches[0].new_snippet.contains("fast"));
    assert!(state.bulk.report.is_none(), "nothing has been replaced yet");

    // The preview job is read-only: both files are byte-identical on disk.
    assert_eq!(std::fs::read(&notes).unwrap(), notes_before);
    assert_eq!(std::fs::read(&nested).unwrap(), nested_before);

    // Nothing is written merely by closing or not confirming the dialog.
    state.start_bulk_preview();
    poll_until(&mut state, "the second preview", |state| state.bulk.preview.is_some() && !state.bulk.scanning);
    assert_eq!(std::fs::read(&notes).unwrap(), notes_before);
    assert_eq!(std::fs::read(&nested).unwrap(), nested_before);
}

#[test]
fn replace_all_writes_files_updates_open_buffers_and_refreshes_the_preview() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let notes = write(&root.join("notes.md"), "# Notes\n\nThe quick brown fox.\n");
    let other = write(&root.join("other.md"), "quick quick\n");
    let mut state = setup_window(&temp, &root);
    open_file(&mut state, notes.clone());
    assert_eq!(
        state.shared().docs().find_path(&lmdv_io::absolute_lexical(&notes)).map(|doc| doc.id),
        state.active_document_id()
    );

    preview(&mut state, "quick", "fast");
    assert_eq!(state.bulk.preview.as_ref().map(|preview| preview.files.len()), Some(2));
    replace_and_wait(&mut state);
    let report = state.bulk.report.clone().expect("report");
    assert_eq!(report.updated.len(), 2, "both files were written: {report:?}");
    assert!(report.skipped.is_empty());
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "# Notes\n\nThe fast brown fox.\n");
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "fast fast\n");

    let doc = state.shared().docs().find_path(&lmdv_io::absolute_lexical(&notes)).expect("open document");
    assert_eq!(doc.text().text(), "# Notes\n\nThe fast brown fox.\n");
    assert!(!doc.is_dirty(), "the rewritten open buffer matches the saved file");
    assert!(state.tabs.iter().any(|tab| tab.document_id() == Some(doc.id) && !tab.view.dirty));
    let notice = notice_text(&state);
    assert!(notice.contains("2 files updated"), "{notice}");
    assert!(notice.contains("notes.md") || notice.contains(&notes.display().to_string()), "{notice}");
    // The preview was rescanned after the write: no "quick" remains.
    let refreshed = state.bulk.preview.as_ref().expect("the preview was refreshed");
    assert!(refreshed.files.is_empty(), "the refreshed preview has no remaining matches");
}

#[test]
fn changed_on_disk_is_skipped_and_reported_not_overwritten() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let changed = write(&root.join("changed.md"), "quick\n");
    let stable = write(&root.join("stable.md"), "quick\n");
    let mut state = setup_window(&temp, &root);
    preview(&mut state, "quick", "fast");
    std::fs::write(&changed, "external change\n").unwrap();

    replace_and_wait(&mut state);
    let report = state.bulk.report.clone().expect("report");
    assert_eq!(report.updated.len(), 1, "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert_eq!(report.skipped[0].reason, BulkSkipReason::ChangedSincePreview);
    assert_eq!(report.skipped[0].path.file_name().and_then(|name| name.to_str()), Some("changed.md"));
    assert_eq!(std::fs::read_to_string(&changed).unwrap(), "external change\n");
    assert_eq!(std::fs::read_to_string(&stable).unwrap(), "fast\n");
}

#[test]
fn a_file_dirty_in_any_window_is_skipped_and_listed() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let clean = write(&root.join("clean.md"), "quick\n");
    let dirty = write(&root.join("dirty.md"), "quick\n");
    let shared = test_support::shared(&temp);
    let mut second = WindowState::new(shared.clone());
    open_file(&mut second, dirty.clone());
    let dirty_doc = second.active_tab().and_then(Tab::document).cloned().expect("the dirty window's document");
    dirty_doc.apply(0..5, "changed");
    assert!(dirty_doc.is_dirty());
    let mut tx = Tx::default();
    second.poll(0.0, &mut tx);

    let mut first = WindowState::new(shared);
    first.browser.root = Some(lmdv_io::absolute_lexical(&root));
    first.open_bulk_replace_dialog();
    preview(&mut first, "quick", "fast");
    replace_and_wait(&mut first);
    let report = first.bulk.report.clone().expect("report");
    assert_eq!(report.updated.len(), 1, "{report:?}");
    assert_eq!(report.skipped.len(), 1, "{report:?}");
    assert_eq!(report.skipped[0].reason, BulkSkipReason::DirtyBuffer);
    assert_eq!(report.skipped[0].path.file_name().and_then(|name| name.to_str()), Some("dirty.md"));
    assert_eq!(std::fs::read_to_string(&dirty).unwrap(), "quick\n", "the dirty file was not overwritten");
    assert_eq!(std::fs::read_to_string(&clean).unwrap(), "fast\n");
    assert!(dirty_doc.is_dirty(), "the user's dirty buffer is preserved");
    let notice = notice_text(&first);
    assert!(notice.contains("1 skipped"), "{notice}");
    assert!(notice.contains("dirty.md"), "{notice}");
}

#[test]
fn replace_preserves_crlf_and_keeps_the_no_bom_save_policy() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let file = write(&root.join("crlf.md"), b"\xEF\xBB\xBFquick\r\nline quick\r\n");
    let preview = scan_folder(&root, "quick", "fast", &FindOptions::default(), &BulkLimits::default()).unwrap();
    assert_eq!(preview.files.len(), 1);
    let entry = &preview.files[0];
    assert_eq!(entry.eol, Eol::CrLf);
    assert!(entry.had_bom);
    let targets = vec![BulkWriteTarget {
        path: entry.path.clone(),
        meta: entry.meta,
        hash: entry.hash,
        matches: entry.matches.len(),
    }];
    let outcomes = write_targets("quick", "fast", &FindOptions::default(), &targets, &Default::default());
    assert_eq!(outcomes.len(), 1);
    match &outcomes[0] {
        BulkWriteOutcome::Updated { eol, .. } => assert_eq!(*eol, Eol::CrLf),
        other => panic!("expected an updated outcome, got {other:?}"),
    }
    let bytes = std::fs::read(&file).unwrap();
    assert_eq!(bytes, b"fast\r\nline fast\r\n", "CRLF stays CRLF; the BOM is never re-added");

    // A clean file without a BOM keeps LF and stays without a BOM.
    let lf = write(&root.join("lf.md"), "quick\n");
    let preview = scan_folder(&root, "quick", "fast", &FindOptions::default(), &BulkLimits::default()).unwrap();
    let entry = preview.files.iter().find(|entry| entry.relative == "lf.md").unwrap();
    assert_eq!(entry.eol, Eol::Lf);
    let targets = vec![BulkWriteTarget {
        path: entry.path.clone(),
        meta: entry.meta,
        hash: entry.hash,
        matches: entry.matches.len(),
    }];
    write_targets("quick", "fast", &FindOptions::default(), &targets, &Default::default());
    assert_eq!(std::fs::read(&lf).unwrap(), b"fast\n");
}

#[test]
fn scan_is_bounded_by_depth_count_size_and_match_cap() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    write(&root.join("ok.md"), "match\n");
    write(&root.join("large.md"), "match match match match\n");
    write(&root.join("nested/a.md"), "match\n");
    write(&root.join(".hidden/x.md"), "match\n");
    write(&root.join("assets/x.md"), "match\n");
    write(&root.join("build/x.md"), "match\n");
    write(&root.join("l1/l2/l3/l4/too-deep.md"), "match\n");
    write(&root.join("notes.txt"), "match\n");

    let limits = BulkLimits { max_depth: 4, max_files: 10, max_file_bytes: 20, max_total_bytes: 1024, max_matches: 10 };
    let preview = scan_folder(&root, "match", "hit", &FindOptions::default(), &limits).unwrap();
    let names: Vec<&str> = preview.files.iter().map(|file| file.relative.as_str()).collect();
    assert_eq!(names, ["nested/a.md", "ok.md"], "hidden/assets/build/deep/non-Markdown are excluded: {names:?}");
    assert_eq!(preview.skipped_oversize, 1, "large.md was skipped by the per-file byte cap");
    assert!(!preview.truncated);
    assert_eq!(preview.scanned_files, 2);

    let depth =
        scan_folder(&root, "match", "hit", &FindOptions::default(), &BulkLimits { max_depth: 1, ..limits }).unwrap();
    assert_eq!(depth.files.iter().map(|file| file.relative.as_str()).collect::<Vec<_>>(), ["ok.md"]);

    let files =
        scan_folder(&root, "match", "hit", &FindOptions::default(), &BulkLimits { max_files: 1, ..limits }).unwrap();
    assert!(files.truncated, "the file cap marks the preview incomplete");
    assert_eq!(files.scanned_files, 1);

    let capped =
        scan_folder(&root, "match", "hit", &FindOptions::default(), &BulkLimits { max_matches: 1, ..limits }).unwrap();
    assert!(capped.truncated, "the match cap marks the preview incomplete");
    assert_eq!(capped.total_matches, 1);
    assert_eq!(capped.files.len(), 1);
}

#[test]
fn default_limits_raise_the_size_match_and_file_caps() {
    assert_eq!(MAX_BULK_FILE_BYTES, 8 * 1024 * 1024, "8 MiB per file");
    assert_eq!(MAX_BULK_TOTAL_BYTES, 64 * 1024 * 1024, "64 MiB total");
    assert_eq!(MAX_BULK_MATCHES, 20_000, "20,000 matches");
    assert_eq!(MAX_BULK_FILES, 4_000, "4,000 files");
    assert_eq!(lmdv_io::tree::MAX_TREE_FILES, 2_000, "the browser listing keeps its own cap");
    let limits = BulkLimits::default();
    assert_eq!(limits.max_file_bytes, 8 * 1024 * 1024);
    assert_eq!(limits.max_total_bytes, 64 * 1024 * 1024);
    assert_eq!(limits.max_matches, 20_000);
    assert_eq!(limits.max_files, 4_000);
}

#[test]
fn a_file_above_the_old_two_mib_cap_is_scanned_by_default() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let mut body = String::with_capacity(2 * 1024 * 1024 + 64);
    body.push_str(&"a".repeat(2 * 1024 * 1024));
    body.push_str("\nneedle\n");
    write(&root.join("big.md"), body);

    let preview = scan_folder(&root, "needle", "found", &FindOptions::default(), &BulkLimits::default()).unwrap();
    assert_eq!(preview.skipped_oversize, 0, "a file over the old 2 MiB cap is inside the new 8 MiB cap");
    assert_eq!(preview.files.len(), 1);
    assert_eq!(preview.files[0].relative, "big.md");
    assert_eq!(preview.total_matches, 1);
    assert!(!preview.truncated);
}

#[test]
fn the_bulk_scene_draws_the_dialog_and_grouped_preview_tree() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::view::scene_bulk_replace(&mut state);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    let elements = runtime.elements();
    let by_key = |key: &str| {
        elements
            .iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no element keyed {key}"))
    };
    assert!(by_key("bulk-find-input").key.as_deref() == Some("bulk-find-input"));
    assert_eq!(by_key("bulk-file-count-1").text.as_deref(), Some("2 matches"));
    assert!(
        by_key("bulk-old-1-0").text.as_deref().is_some_and(|text| text.contains("The quick brown fox.")),
        "the old snippet is in the tree"
    );
    assert!(
        by_key("bulk-new-1-0").text.as_deref().is_some_and(|text| text.contains("The fast brown fox.")),
        "the new snippet is in the tree"
    );
    assert_eq!(by_key("bulk-replace-all").role, "button");
    assert!(
        elements.iter().any(|element| element.text.as_deref().is_some_and(|text| text.contains("Replace in folder")))
    );
    assert!(by_key("bulk-scope").text.as_deref().is_some_and(|text| text.contains("Folder:")));
}
