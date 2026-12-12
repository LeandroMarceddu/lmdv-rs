//! Tests for the pure workspace data model (OI-210).
//!
//! No filesystem, no store, no windows: every assertion is on an in-memory
//! `WorkspaceFile` or on JSON text. Names and paths are checked as data only.

use std::path::PathBuf;

use serde_json::json;

use crate::workspaces::{WorkspaceFile, find, names, remove, upsert};

#[test]
fn upsert_creates_a_workspace_and_find_locates_it() {
    let mut file = WorkspaceFile::default();
    assert_eq!(file.schema, 0, "a fresh in-memory file is unversioned until the first entry");

    upsert(&mut file, "  Work  ", vec![PathBuf::from("notes.md"), PathBuf::from("/tmp/a.md")]);

    assert_eq!(file.schema, 1, "a file with a new entry is written as schema 1");
    assert_eq!(file.workspaces.len(), 1);
    assert_eq!(file.workspaces[0].name, "Work", "names are stored trimmed");
    assert_eq!(file.workspaces[0].paths, vec![PathBuf::from("notes.md"), PathBuf::from("/tmp/a.md")]);
    let found = find(&file, "Work").expect("find by exact name");
    assert_eq!(found.paths, file.workspaces[0].paths);
    assert!(find(&file, "missing").is_none());
    assert_eq!(names(&file), vec!["Work".to_owned()]);
}

#[test]
fn upsert_replaces_an_existing_name_case_insensitively() {
    let mut file = WorkspaceFile::default();
    upsert(&mut file, "Work", vec![PathBuf::from("old.md")]);
    upsert(&mut file, "work", vec![PathBuf::from("new.md"), PathBuf::from("two.md")]);

    assert_eq!(file.workspaces.len(), 1, "no second entry for a name differing only in case");
    let found = find(&file, "WORK").expect("the replaced entry is findable under any case");
    assert_eq!(found.name, "work", "the latest trimmed spelling wins");
    assert_eq!(found.paths, vec![PathBuf::from("new.md"), PathBuf::from("two.md")]);
    assert_eq!(names(&file), vec!["work".to_owned()]);
}

#[test]
fn lookup_and_removal_ignore_case_and_surrounding_space() {
    let mut file = WorkspaceFile::default();
    upsert(&mut file, "Reading", vec![PathBuf::from("a.md")]);
    upsert(&mut file, "Writing", vec![PathBuf::from("b.md")]);

    assert!(find(&file, "reading").is_some());
    assert!(find(&file, "  READING  ").is_some());
    assert_eq!(find(&file, "reading").unwrap().paths, vec![PathBuf::from("a.md")]);

    assert!(remove(&mut file, "READING"));
    assert!(!remove(&mut file, "Reading"), "a second removal finds nothing");
    assert!(!remove(&mut file, "nope"));
    assert_eq!(names(&file), vec!["Writing".to_owned()], "the other workspace survives");
}

#[test]
fn remove_from_an_empty_file_is_a_no_op() {
    let mut file = WorkspaceFile::default();
    assert!(!remove(&mut file, "anything"));
    assert_eq!(file, WorkspaceFile::default(), "a failed removal does not alter the file");
}

#[test]
fn invalid_names_leave_the_file_untouched() {
    let mut file = WorkspaceFile::default();
    upsert(&mut file, "Keep", vec![PathBuf::from("keep.md")]);
    let before = file.clone();

    upsert(&mut file, "", vec![PathBuf::from("bad.md")]);
    upsert(&mut file, "   \t  ", vec![PathBuf::from("bad.md")]);
    upsert(&mut file, "line\nbreak", vec![PathBuf::from("bad.md")]);
    upsert(&mut file, "carriage\rreturn", vec![PathBuf::from("bad.md")]);

    assert_eq!(file, before, "invalid names do not add, replace, or bump the schema");
    assert!(find(&file, "").is_none());
    assert!(find(&file, "line\nbreak").is_none());

    // Only *internal* newlines are invalid: surrounding whitespace is trimmed.
    upsert(&mut file, "\n Extra \r", vec![PathBuf::from("extra.md")]);
    assert_eq!(file.workspaces[1].name, "Extra");
    assert!(find(&file, "EXTRA").is_some());
}

#[test]
fn names_keep_insertion_order_and_are_detached() {
    let mut file = WorkspaceFile::default();
    upsert(&mut file, "First", vec![]);
    upsert(&mut file, "Second", vec![]);

    let mut listed = names(&file);
    assert_eq!(listed, vec!["First".to_owned(), "Second".to_owned()]);
    listed[0].push('!');
    assert_eq!(names(&file)[0], "First", "the returned vector does not alias the file");
}

#[test]
fn paths_are_kept_verbatim() {
    let raw = vec![PathBuf::from("./a/../b.md"), PathBuf::from(""), PathBuf::from(" spaced name.md ")];
    let mut file = WorkspaceFile::default();
    upsert(&mut file, "Raw", raw.clone());
    assert_eq!(find(&file, "Raw").unwrap().paths, raw, "no I/O, no normalization, no dedup");
}

#[test]
fn json_round_trip_preserves_names_paths_and_schema() {
    let mut file = WorkspaceFile::default();
    upsert(&mut file, "Docs", vec![PathBuf::from("docs/readme.md"), PathBuf::from("C:\\notes\\x.md")]);
    upsert(&mut file, "Empty", vec![]);

    let json = serde_json::to_string(&file).expect("serialization");
    let parsed: WorkspaceFile = serde_json::from_str(&json).expect("deserialization");
    assert_eq!(parsed, file);
    assert_eq!(parsed.schema, 1);
    let docs = find(&parsed, "docs").expect("Docs survives the round trip");
    assert_eq!(docs.paths, vec![PathBuf::from("docs/readme.md"), PathBuf::from("C:\\notes\\x.md")]);
    assert_eq!(names(&parsed), vec!["Docs".to_owned(), "Empty".to_owned()]);
}

#[test]
fn deserialization_tolerates_schema_zero_and_missing_fields() {
    let mut legacy: WorkspaceFile = serde_json::from_value(json!({
        "schema": 0,
        "workspaces": [{ "name": "Old", "paths": ["old.md"] }]
    }))
    .expect("schema 0 files still load");
    assert_eq!(legacy.schema, 0);
    assert_eq!(find(&legacy, "old").unwrap().paths, vec![PathBuf::from("old.md")]);

    let missing: WorkspaceFile = serde_json::from_value(json!({})).expect("a file with no fields loads as empty");
    assert_eq!(missing, WorkspaceFile::default());

    upsert(&mut legacy, "Old", vec![PathBuf::from("new.md")]);
    assert_eq!(legacy.schema, 1, "the first upsert normalizes a legacy file");
    assert_eq!(legacy.workspaces.len(), 1);
    assert_eq!(find(&legacy, "old").unwrap().paths, vec![PathBuf::from("new.md")]);
}
