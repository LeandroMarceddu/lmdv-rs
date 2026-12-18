//! OI-244: rename/move link rewriting, confirmation gating, collisions, EOL
//! preservation and open-tab relocation.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lmdv_core::{DocStatus, DocumentKey, ScrollAnchor};
use rune::Tx;
use tempfile::TempDir;

use crate::backlinks::{rewrite_links_for_move, rewrite_moved_document_links};
use crate::test_support;
use crate::window::{NoticeKind, RenameAffected, RenameDialog, Tab, WindowState};

fn window(temp: &TempDir) -> WindowState {
    WindowState::new(test_support::shared(temp))
}

fn poll_until(state: &mut WindowState, what: &str, mut done: impl FnMut(&WindowState) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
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

fn submit(state: &mut WindowState, name: &str, folder: &str) {
    state.open_rename_dialog();
    state.rename_name.replace_text(name);
    state.rename_folder.replace_text(folder);
    state.submit_rename_form();
}

fn wait_confirm(state: &mut WindowState) {
    poll_until(state, "the link confirmation dialog", |state| {
        matches!(state.ui.rename.as_ref(), Some(RenameDialog::Confirm(_)))
    });
}

fn wait_done(state: &mut WindowState) {
    poll_until(state, "the rename to finish", |state| state.ui.rename_progress.is_none());
}

#[test]
fn rename_link_rewrite_handles_markdown_and_wiki_spellings() {
    let source = concat!(
        "# Index\n\n",
        "[first](./target.md#part) and [second](sub/../target.md?raw=1) and ",
        "[[target]] and [[target#part|alias]].\n\n",
        "```md\n[code](./target.md)\n[[target]]\n```\n\n",
        "`[inline](./target.md)` and [other](./other.md)\n",
    );
    let rewrite = rewrite_links_for_move(
        source,
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &[],
    );
    assert_eq!(rewrite.replacements, 4);
    assert!(rewrite.text.contains("[first](./renamed.md#part)"));
    assert!(rewrite.text.contains("[second](renamed.md?raw=1)"));
    assert!(rewrite.text.contains("[[renamed]]"));
    assert!(rewrite.text.contains("[[renamed#part|alias]]"));
    assert!(rewrite.text.contains("[code](./target.md)"), "fenced code is literal");
    assert!(rewrite.text.contains("[[target]]\n```"), "wiki in fenced code is literal");
    assert!(rewrite.text.contains("`[inline](./target.md)`"), "inline code is literal");
    assert!(rewrite.text.contains("[other](./other.md)"), "unrelated links stay");

    let moved = rewrite_links_for_move(
        "[t](./target.md) [[target]] [[./target.md]]",
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/archive/new-name.md"),
        &["target".to_owned()],
    );
    assert_eq!(moved.replacements, 3);
    assert!(moved.text.contains("[t](./archive/new-name.md)"));
    assert!(moved.text.contains("[[new-name]]"));
    assert!(moved.text.contains("[[./archive/new-name.md]]"));

    let nested = rewrite_links_for_move(
        "[up](../target.md#x) [[target]]",
        Path::new("/docs/notes/a.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &["target".to_owned()],
    );
    assert_eq!(nested.text, "[up](../renamed.md#x) [[renamed]]");
}

#[test]
fn moved_document_own_links_are_rebased_for_sibling_parent_and_child() {
    use crate::backlinks::rewrite_moved_document_links;

    let source = concat!(
        "# Target\n\n",
        "[sibling](sibling.md)\n",
        "[parent](../index.md)\n",
        "[child](sub/child.md)\n",
        "[frag](sibling.md#part)\n",
        "[internal](#top)\n",
        "[absolute](/docs/notes/other.md)\n",
        "[external](https://example.com/x)\n",
        "[[sibling]] and [[sub/child#part|Child]]\n",
        "`[code](sibling.md)`\n",
    );
    let old_path = Path::new("/docs/notes/a.md");
    let new_path = Path::new("/docs/archive/deep/a.md");
    let rewrite = rewrite_moved_document_links(source, old_path, new_path);
    assert_eq!(rewrite.replacements, 6);
    assert!(rewrite.text.contains("[sibling](../../notes/sibling.md)"), "{}", rewrite.text);
    assert!(rewrite.text.contains("[parent](../../index.md)"), "{}", rewrite.text);
    assert!(rewrite.text.contains("[child](../../notes/sub/child.md)"), "{}", rewrite.text);
    assert!(rewrite.text.contains("[frag](../../notes/sibling.md#part)"), "{}", rewrite.text);
    assert!(rewrite.text.contains("[internal](#top)"), "internal fragments stay");
    assert!(rewrite.text.contains("[absolute](/docs/notes/other.md)"), "absolute links stay");
    assert!(rewrite.text.contains("[external](https://example.com/x)"), "external links stay");
    assert!(rewrite.text.contains("[[../../notes/sibling]]"), "{}", rewrite.text);
    assert!(rewrite.text.contains("[[../../notes/sub/child#part|Child]]"), "{}", rewrite.text);
    assert!(rewrite.text.contains("`[code](sibling.md)`"), "inline code stays literal");

    // A rename in the same folder needs no rewrite at all.
    let unchanged = rewrite_moved_document_links(source, Path::new("/docs/a.md"), Path::new("/docs/b.md"));
    assert!(unchanged.text.contains("[sibling](sibling.md)"), "same-folder relative links do not move");
}

#[test]
fn moving_a_document_rewrites_its_own_links_and_counts_them() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let old_path = write(
        &root.join("notes/target.md"),
        concat!(
            "# Target\n\n",
            "[sibling](./sibling.md)\n",
            "[parent](../index.md)\n",
            "[child](sub/child.md)\n",
            "[[sibling]]\n",
            "[internal](#top)\n",
        ),
    );
    write(&root.join("notes/sibling.md"), "# Sibling\n");
    write(&root.join("notes/sub/child.md"), "# Child\n");
    write(&root.join("index.md"), "# Index\n");
    std::fs::create_dir_all(root.join("archive/deep")).unwrap();
    let mut state = window(&temp);
    open_file(&mut state, old_path.clone());
    let moved_doc = state.active_document_id().expect("the moved document");
    let folder = root.join("archive/deep").display().to_string();

    submit(&mut state, "target.md", &folder);
    wait_confirm(&mut state);
    let confirm = match state.ui.rename.as_ref() {
        Some(RenameDialog::Confirm(confirm)) => confirm.clone(),
        _ => unreachable!(),
    };
    let row = confirm
        .affected
        .iter()
        .find(|entry| entry.path == lmdv_io::absolute_lexical(&old_path))
        .expect("the moved document is in the confirmation");
    assert_eq!(row.doc, Some(moved_doc));
    assert_eq!(row.links, 4, "sibling, parent, child and wiki links all change");
    assert!(std::fs::read_to_string(&old_path).unwrap().contains("./sibling.md"));
    assert!(!root.join("archive/deep/target.md").exists());

    state.confirm_rename();
    wait_done(&mut state);
    let new_path = root.join("archive/deep/target.md");
    let saved = std::fs::read_to_string(&new_path).unwrap();
    assert!(saved.contains("[sibling](../../notes/sibling.md)"), "{saved}");
    assert!(saved.contains("[parent](../../index.md)"), "{saved}");
    assert!(saved.contains("[child](../../notes/sub/child.md)"), "{saved}");
    assert!(saved.contains("[[../../notes/sibling]]"), "{saved}");
    assert!(saved.contains("[internal](#top)"), "{saved}");
    assert!(!old_path.exists());
    let document = state.shared().docs().find_path(&lmdv_io::absolute_lexical(&new_path)).expect("moved doc");
    assert!(!document.is_dirty(), "the moved document's own rewrite was saved");
}

#[test]
fn foreign_window_editor_refuses_rewrite_with_clear_notice() {
    let temp = TempDir::new().unwrap();
    let target = write(&temp.path().join("target.md"), "# Target\n");
    let index_path = temp.path().join("index.md");
    let index_source = "[t](./target.md)\n";
    write(&index_path, index_source);
    let shared = test_support::shared(&temp);
    let mut first = WindowState::new(shared.clone());
    let mut second = WindowState::new(shared);
    open_file(&mut first, index_path.clone());
    open_file(&mut first, target.clone());
    open_file(&mut second, index_path.clone());
    assert!(second.enter_editor(None, &mut Tx::default()), "the second window holds the edit lease");
    assert!(
        second
            .active_tab()
            .and_then(Tab::document)
            .and_then(|document| document.lease_holder())
            .is_some_and(|lease| lease.window == second.id()),
        "the second window really holds the lease"
    );

    submit(&mut first, "renamed.md", &temp.path().display().to_string());
    poll_until(
        &mut first,
        "the foreign-editor refusal",
        |state| matches!(state.ui.rename.as_ref(), Some(RenameDialog::Form(form)) if !form.scanning && form.error.is_some()),
    );
    let notice = first.ui.notice.as_ref().expect("the refusal notice");
    assert_eq!(notice.kind, NoticeKind::Error);
    assert!(notice.text.contains("another window"), "{}", notice.text);
    assert!(notice.text.contains("Save or close"), "{}", notice.text);
    assert!(matches!(first.ui.rename.as_ref(), Some(RenameDialog::Form(_))), "no confirmation was shown");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "# Target\n");
    assert!(!temp.path().join("renamed.md").exists());
    assert_eq!(std::fs::read_to_string(&index_path).unwrap(), index_source);
}

#[test]
fn confirmation_gates_every_write_and_relocates_the_open_tab() {
    let temp = TempDir::new().unwrap();
    let target = write(&temp.path().join("target.md"), "# Target\n");
    let index_path = temp.path().join("index.md");
    let index_source = "# Index\n\nSee [target](./target.md) and [[target]].\n";
    write(&index_path, index_source);
    let mut state = window(&temp);
    open_file(&mut state, index_path.clone());
    open_file(&mut state, target.clone());
    state.shared().remember_position(&target, &ScrollAnchor { id: "h1".to_owned(), offset: 18.0 });
    state.shared().record_recent(target.clone(), 123);

    submit(&mut state, "renamed.md", &temp.path().display().to_string());
    wait_confirm(&mut state);
    let confirm = match state.ui.rename.as_ref() {
        Some(RenameDialog::Confirm(confirm)) => confirm.clone(),
        _ => unreachable!(),
    };
    assert_eq!(confirm.affected.len(), 2, "the moved document is listed beside its linking document");
    let row = confirm.affected.iter().find(|entry| entry.path == index_path).expect("the linking document row");
    assert_eq!(row.links, 2);
    let moved_row = confirm
        .affected
        .iter()
        .find(|entry| entry.path == lmdv_io::absolute_lexical(&target))
        .expect("the moved document row");
    assert!(moved_row.doc.is_some());
    assert_eq!(moved_row.links, 0, "rename-only keeps its own relative links");
    // Mandatory gate: nothing moved or rewritten before Continue.
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "# Target\n");
    assert!(!temp.path().join("renamed.md").exists());
    assert_eq!(std::fs::read_to_string(&index_path).unwrap(), index_source);

    state.confirm_rename();
    wait_done(&mut state);
    let moved = temp.path().join("renamed.md");
    assert!(moved.exists());
    assert!(!target.exists());
    let rewritten = std::fs::read_to_string(&index_path).unwrap();
    assert!(rewritten.contains("[target](./renamed.md)"), "{rewritten}");
    assert!(rewritten.contains("[[renamed]]"), "{rewritten}");

    // The moved document keeps its one tab, key, title, position and recent.
    let doc = state.shared().docs().find_path(&moved).expect("the new path finds the document");
    assert!(state.shared().docs().find_path(&target).is_none(), "the old path is gone");
    assert_eq!(*doc.key.borrow(), DocumentKey::File(lmdv_io::absolute_lexical(&moved)));
    let views: Vec<_> = state.tabs().iter().filter(|tab| tab.document_id() == Some(doc.id)).collect();
    assert_eq!(views.len(), 1, "one tab per document");
    assert_eq!(views[0].full_title(), "renamed.md");
    assert_eq!(state.shared().position_for(&moved).map(|anchor| anchor.id), Some("h1".to_owned()));
    assert!(state.shared().position_for(&target).is_none());
    let recent = state
        .shared()
        .recents()
        .iter()
        .find(|recent| recent.path == moved)
        .cloned()
        .expect("the moved document keeps its recent entry");
    assert_eq!(recent.opened_at, 123);
    assert!(state.shared().recents().iter().all(|recent| recent.path != target));
    let new_path = lmdv_io::absolute_lexical(&moved);
    assert!(state.shared().position_for(&new_path).is_some(), "stored position follows the canonical path");
}

#[test]
fn collision_and_missing_parent_are_localized_refusals() {
    let temp = TempDir::new().unwrap();
    let target = write(&temp.path().join("target.md"), "old\n");
    let existing = write(&temp.path().join("taken.md"), "keep\n");
    let index_path = temp.path().join("index.md");
    write(&index_path, "[t](./target.md)\n");
    let mut state = window(&temp);
    open_file(&mut state, index_path.clone());
    open_file(&mut state, target.clone());

    submit(&mut state, "taken.md", &temp.path().display().to_string());
    poll_until(
        &mut state,
        "the collision refusal",
        |state| matches!(state.ui.rename.as_ref(), Some(RenameDialog::Form(form)) if !form.scanning && form.error.is_some()),
    );
    let notice = state.ui.notice.as_ref().expect("a localized error notice");
    assert_eq!(notice.kind, NoticeKind::Error);
    assert!(notice.text.contains("already exists"), "{}", notice.text);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old\n");
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "keep\n");
    assert_eq!(std::fs::read_to_string(&index_path).unwrap(), "[t](./target.md)\n");
    assert!(matches!(state.ui.rename.as_ref(), Some(RenameDialog::Form(_))));

    submit(&mut state, "target.md", &temp.path().join("missing").display().to_string());
    poll_until(
        &mut state,
        "the missing-parent refusal",
        |state| matches!(state.ui.rename.as_ref(), Some(RenameDialog::Form(form)) if !form.scanning && form.error.as_deref().is_some_and(|text| text.contains("does not exist"))),
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old\n");
    assert!(!temp.path().join("missing").exists());
}

#[test]
fn link_rewrites_preserve_crlf_for_open_and_folder_files() {
    let temp = TempDir::new().unwrap();
    let target = write(&temp.path().join("target.md"), "# Target\r\n");
    let index_path = temp.path().join("index.md");
    let index_bytes = b"# Index\r\n\r\n[t](./target.md)\r\n";
    write(&index_path, index_bytes);
    let folder_path = temp.path().join("notes.md");
    let folder_bytes = b"# Notes\r\n\r\n[w](./target.md#part)\r\n";
    write(&folder_path, folder_bytes);
    let mut state = window(&temp);
    open_file(&mut state, index_path.clone());
    open_file(&mut state, target.clone());

    submit(&mut state, "renamed.md", &temp.path().display().to_string());
    wait_confirm(&mut state);
    let confirm = match state.ui.rename.as_ref() {
        Some(RenameDialog::Confirm(confirm)) => confirm.clone(),
        _ => unreachable!(),
    };
    assert!(
        confirm.affected.iter().any(|entry| entry.path == folder_path && entry.doc.is_none()),
        "the folder inventory finds the unopened linking file"
    );
    assert!(confirm.affected.iter().all(|entry| !entry.dirty));

    state.confirm_rename();
    wait_done(&mut state);
    assert_eq!(std::fs::read(&index_path).unwrap(), b"# Index\r\n\r\n[t](./renamed.md)\r\n");
    assert_eq!(std::fs::read(&folder_path).unwrap(), b"# Notes\r\n\r\n[w](./renamed.md#part)\r\n");
}

#[test]
fn rename_rewrites_links_across_the_browser_root_and_destination_folder() {
    let temp = TempDir::new().unwrap();
    let target = write(&temp.path().join("src/target.md"), "# Target\n");
    let dest_link = write(&temp.path().join("dest/link.md"), "# Dest\n\n[t](../src/target.md)\n");
    let notes_link = write(&temp.path().join("notes/other.md"), "# Notes\n\n[t](../src/target.md)\n");
    let mut state = window(&temp);
    state.set_browser_root(temp.path().to_path_buf());
    open_file(&mut state, target.clone());

    submit(&mut state, "renamed.md", &temp.path().join("dest").display().to_string());
    wait_confirm(&mut state);
    let confirm = match state.ui.rename.as_ref() {
        Some(RenameDialog::Confirm(confirm)) => confirm.clone(),
        _ => unreachable!(),
    };
    assert!(
        confirm.affected.iter().any(|entry| entry.path == dest_link),
        "the destination-folder file linking the moved document is found: {:?}",
        confirm.affected
    );
    assert!(
        confirm.affected.iter().any(|entry| entry.path == notes_link),
        "files elsewhere under the browser root are scanned: {:?}",
        confirm.affected
    );
    state.confirm_rename();
    wait_done(&mut state);
    assert_eq!(std::fs::read_to_string(&dest_link).unwrap(), "# Dest\n\n[t](renamed.md)\n");
    assert_eq!(std::fs::read_to_string(&notes_link).unwrap(), "# Notes\n\n[t](../dest/renamed.md)\n");
    assert!(temp.path().join("dest/renamed.md").is_file());
}

#[test]
fn dirty_affected_document_is_listed_and_only_saved_after_continue() {
    let temp = TempDir::new().unwrap();
    let target = write(&temp.path().join("target.md"), "# Target\n");
    let index_path = temp.path().join("index.md");
    let index_source = "# Index\n\n[t](./target.md)\n";
    write(&index_path, index_source);
    let mut state = window(&temp);
    open_file(&mut state, index_path.clone());
    open_file(&mut state, target.clone());
    let index_doc = state.tabs().iter().find_map(|tab| {
        let doc = tab.document()?;
        (*doc.key.borrow() == DocumentKey::File(lmdv_io::absolute_lexical(&index_path))).then(|| doc.clone())
    });
    let index_doc = index_doc.expect("the index document");
    let len = index_doc.text().text().len();
    index_doc.apply(len..len, "\nUnsaved note.\n");

    submit(&mut state, "renamed.md", &temp.path().display().to_string());
    wait_confirm(&mut state);
    let confirm = match state.ui.rename.as_ref() {
        Some(RenameDialog::Confirm(confirm)) => confirm.clone(),
        _ => unreachable!(),
    };
    let row = confirm.affected.iter().find(|entry| entry.path == index_path).expect("index row");
    assert!(row.dirty, "the dirty buffer is marked in the confirmation");
    assert_eq!(std::fs::read_to_string(&index_path).unwrap(), index_source, "still not written");
    assert!(!temp.path().join("renamed.md").exists());

    state.confirm_rename();
    wait_done(&mut state);
    let saved = std::fs::read_to_string(&index_path).unwrap();
    assert!(saved.contains("[t](./renamed.md)"), "{saved}");
    assert!(saved.contains("Unsaved note."), "the accepted dirty edit was saved with the rewritten link");
}

#[test]
fn partial_rewrite_reports_updated_and_not_updated_files() {
    let temp = TempDir::new().unwrap();
    let target = write(&temp.path().join("target.md"), "# Target\n");
    let index_path = temp.path().join("index.md");
    write(&index_path, "# Index\n\n[t](./target.md)\n");
    let missing = temp.path().join("vanished.md");
    let mut state = window(&temp);
    open_file(&mut state, index_path.clone());
    open_file(&mut state, target.clone());
    submit(&mut state, "renamed.md", &temp.path().display().to_string());
    wait_confirm(&mut state);
    if let Some(RenameDialog::Confirm(confirm)) = state.ui.rename.as_mut() {
        confirm.affected.push(RenameAffected { path: missing.clone(), doc: None, links: 1, dirty: false });
    }
    state.confirm_rename();
    wait_done(&mut state);
    let notice = state.ui.notice.as_ref().expect("the partial report");
    assert_eq!(notice.kind, NoticeKind::Error);
    assert!(notice.text.contains("Updated:"), "{}", notice.text);
    assert!(notice.text.contains(&index_path.display().to_string()), "{}", notice.text);
    assert!(notice.text.contains("Not updated:"), "{}", notice.text);
    assert!(notice.text.contains("vanished.md"), "{}", notice.text);
    assert!(std::fs::read_to_string(&index_path).unwrap().contains("./renamed.md"));
}

#[test]
fn rename_link_rewrite_handles_html_hrefs_and_multiline_links() {
    let source = concat!(
        "[multi\nline](./target.md) [[target]] ",
        "<a href=\"./target.md#part\">t</a>\n\n",
        "[ref]: ./target.md\n  \"multi\nline title\"\n\n",
        "<a href=\"https://example.com/x\">e</a> <a href=\"#top\">f</a>\n",
    );
    let rewrite = rewrite_links_for_move(
        source,
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &[],
    );
    assert_eq!(rewrite.replacements, 4, "{}", rewrite.text);
    assert!(rewrite.text.contains("[multi\nline](./renamed.md)"), "{}", rewrite.text);
    assert!(rewrite.text.contains("[[renamed]]"), "{}", rewrite.text);
    assert!(rewrite.text.contains("<a href=\"./renamed.md#part\">t</a>"), "{}", rewrite.text);
    assert!(rewrite.text.contains("[ref]: ./renamed.md\n  \"multi\nline title\""), "{}", rewrite.text);
    assert!(rewrite.text.contains("href=\"https://example.com/x\""), "{}", rewrite.text);
    assert!(rewrite.text.contains("<a href=\"#top\">f</a>"), "{}", rewrite.text);

    let moved = rewrite_moved_document_links(
        concat!(
            "[multi\nline](./sibling.md)\n",
            "<a href='./sibling.md?x=1#p'>s</a>\n",
            "<a href=\"../index.md\">up</a>\n",
        ),
        Path::new("/docs/notes/a.md"),
        Path::new("/docs/archive/deep/a.md"),
    );
    assert_eq!(moved.replacements, 3, "{}", moved.text);
    assert!(moved.text.contains("[multi\nline](../../notes/sibling.md)"), "{}", moved.text);
    assert!(moved.text.contains("<a href='../../notes/sibling.md?x=1#p'>s</a>"), "{}", moved.text);
    assert!(moved.text.contains("<a href=\"../../index.md\">up</a>"), "{}", moved.text);
}

#[test]
fn rename_preview_and_rewrite_cover_html_hrefs_and_multiline_links() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let target_source = concat!(
        "# Target\n\n",
        "[sibling\nnext](./sibling.md) and <a href=\"./sibling.md#part\">sib</a> ",
        "and <a href='../index.md'>up</a> and <a href=\"#top\">top</a>.\n",
    );
    let target = write(&root.join("notes/target.md"), target_source);
    write(&root.join("notes/sibling.md"), "# Sibling\n");
    let index_path = root.join("index.md");
    let index_source = concat!(
        "# Index\n\n",
        "[multi\nline](./notes/target.md)\n",
        "<a href=\"./notes/target.md#part\">target</a>\n",
        "[[target]]\n",
        "<a href=\"https://example.com\">external</a>\n",
    );
    write(&index_path, index_source);
    let folder_path = root.join("notes/links.md");
    let folder_source = concat!("[incoming\nfolder](./target.md)\n", "<a href='./target.md?x=1'>target</a>\n",);
    write(&folder_path, folder_source);
    std::fs::create_dir_all(root.join("archive/deep")).unwrap();
    let mut state = window(&temp);
    open_file(&mut state, index_path.clone());
    open_file(&mut state, target.clone());
    let moved_doc = state.active_document_id().expect("the moved document");
    let folder = root.join("archive/deep").display().to_string();

    submit(&mut state, "moved.md", &folder);
    wait_confirm(&mut state);
    let confirm = match state.ui.rename.as_ref() {
        Some(RenameDialog::Confirm(confirm)) => confirm.clone(),
        _ => unreachable!(),
    };
    let moved_row = confirm
        .affected
        .iter()
        .find(|entry| entry.path == lmdv_io::absolute_lexical(&target))
        .expect("the moved document row");
    assert_eq!(moved_row.doc, Some(moved_doc));
    assert_eq!(moved_row.links, 3, "multiline markdown plus two HTML links rebase");
    let index_row = confirm.affected.iter().find(|entry| entry.path == index_path).expect("index row");
    assert_eq!(index_row.links, 3, "multiline markdown, HTML href and wiki change");
    let folder_row = confirm.affected.iter().find(|entry| entry.path == folder_path).expect("folder row");
    assert_eq!(folder_row.doc, None);
    assert_eq!(folder_row.links, 2, "folder file multiline markdown and HTML href change");

    // The confirmation is the write gate; nothing changed yet.
    assert_eq!(std::fs::read_to_string(&target).unwrap(), target_source);
    assert_eq!(std::fs::read_to_string(&index_path).unwrap(), index_source);
    assert_eq!(std::fs::read_to_string(&folder_path).unwrap(), folder_source);
    assert!(!root.join("archive/deep/moved.md").exists());

    state.confirm_rename();
    wait_done(&mut state);
    let saved_moved = std::fs::read_to_string(root.join("archive/deep/moved.md")).unwrap();
    assert!(saved_moved.contains("[sibling\nnext](../../notes/sibling.md)"), "{saved_moved}");
    assert!(saved_moved.contains("<a href=\"../../notes/sibling.md#part\">sib</a>"), "{saved_moved}");
    assert!(saved_moved.contains("<a href='../../index.md'>up</a>"), "{saved_moved}");
    assert!(saved_moved.contains("<a href=\"#top\">top</a>"), "{saved_moved}");
    let saved_index = std::fs::read_to_string(&index_path).unwrap();
    assert!(saved_index.contains("[multi\nline](./archive/deep/moved.md)"), "{saved_index}");
    assert!(saved_index.contains("<a href=\"./archive/deep/moved.md#part\">target</a>"), "{saved_index}");
    assert!(saved_index.contains("[[moved]]"), "{saved_index}");
    assert!(saved_index.contains("<a href=\"https://example.com\">external</a>"), "{saved_index}");
    let saved_folder = std::fs::read_to_string(&folder_path).unwrap();
    assert!(saved_folder.contains("[incoming\nfolder](../archive/deep/moved.md)"), "{saved_folder}");
    assert!(saved_folder.contains("<a href='../archive/deep/moved.md?x=1'>target</a>"), "{saved_folder}");
}
