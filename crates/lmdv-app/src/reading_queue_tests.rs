//! Unit tests for the pure reading queue (OI-206).

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use crate::reading_queue::ReadingQueue;

/// Builds a queue by enqueuing `items` in the given (possibly unsorted) order.
fn queue_with(items: &[&str]) -> ReadingQueue {
    let mut queue = ReadingQueue::default();
    for item in items {
        assert!(queue.enqueue(PathBuf::from(item)));
    }
    queue
}

#[test]
fn a_new_queue_is_empty() {
    let mut queue = ReadingQueue::default();
    assert_eq!(queue.paths(), Vec::<PathBuf>::new());
    assert!(!queue.contains(Path::new("a.md")));
    assert!(!queue.dequeue(Path::new("a.md")));
    assert_eq!(queue.next_unread(&|_| false), None);
    assert_eq!(queue.next_unread(&|_| true), None);
}

#[test]
fn enqueue_adds_a_path_and_reports_a_duplicate() {
    let mut queue = ReadingQueue::default();
    assert!(queue.enqueue(PathBuf::from("a.md")), "a new path is added");
    assert!(queue.contains(Path::new("a.md")));
    assert!(!queue.enqueue(PathBuf::from("a.md")), "a duplicate is reported");
    assert_eq!(queue.paths(), vec![PathBuf::from("a.md")], "the duplicate is stored once");
}

#[test]
fn dequeue_removes_a_queued_path_and_reports_a_missing_one() {
    let mut queue = queue_with(&["a.md", "b.md"]);
    assert!(queue.dequeue(Path::new("a.md")), "a queued path is removed");
    assert!(!queue.contains(Path::new("a.md")));
    assert_eq!(queue.paths(), vec![PathBuf::from("b.md")]);
    assert!(!queue.dequeue(Path::new("a.md")), "a second removal reports false");
    assert!(!queue.dequeue(Path::new("missing.md")), "an absent path reports false");
    assert_eq!(queue.paths(), vec![PathBuf::from("b.md")], "failed removals change nothing");
}

#[test]
fn a_dequeued_path_can_be_enqueued_again() {
    let mut queue = queue_with(&["a.md"]);
    assert!(queue.dequeue(Path::new("a.md")));
    assert!(!queue.contains(Path::new("a.md")));
    assert!(queue.enqueue(PathBuf::from("a.md")), "it is new to the queue again");
    assert_eq!(queue.paths(), vec![PathBuf::from("a.md")]);
}

#[test]
fn paths_are_lexicographic_regardless_of_insertion_order() {
    let scrambled = queue_with(&["z.md", "a.md", "m.md"]);
    let sorted = queue_with(&["a.md", "m.md", "z.md"]);
    let expected = vec![PathBuf::from("a.md"), PathBuf::from("m.md"), PathBuf::from("z.md")];
    assert_eq!(scrambled.paths(), expected);
    assert_eq!(sorted.paths(), expected);
    assert_eq!(scrambled, sorted, "insertion order never affects the queue");
}

#[test]
fn paths_order_by_the_whole_path_not_just_the_file_name() {
    let queue = queue_with(&["docs/z.md", "docs/a.md", "a.md"]);
    assert_eq!(queue.paths(), vec![PathBuf::from("a.md"), PathBuf::from("docs/a.md"), PathBuf::from("docs/z.md")]);
}

#[test]
fn next_unread_returns_the_first_unread_path_in_order() {
    let queue = queue_with(&["a.md", "b.md", "c.md"]);
    // a and b have stored positions; c does not.
    let read = |path: &Path| path == Path::new("a.md") || path == Path::new("b.md");
    assert_eq!(queue.next_unread(&read), Some(PathBuf::from("c.md")));

    // With nothing read, the first path in order wins.
    assert_eq!(queue.next_unread(&|_| false), Some(PathBuf::from("a.md")));
}

#[test]
fn next_unread_walks_in_order_and_stops_at_the_first_unread_path() {
    let queue = queue_with(&["a.md", "b.md", "c.md"]);
    let seen = RefCell::new(Vec::new());
    let read = |path: &Path| {
        seen.borrow_mut().push(path.to_path_buf());
        path == Path::new("a.md")
    };
    assert_eq!(queue.next_unread(&read), Some(PathBuf::from("b.md")));
    assert_eq!(
        seen.into_inner(),
        vec![PathBuf::from("a.md"), PathBuf::from("b.md")],
        "c is never asked about once b is unread"
    );
}

#[test]
fn next_unread_is_none_when_every_queued_path_is_read() {
    let queue = queue_with(&["a.md", "b.md", "c.md"]);
    assert_eq!(queue.next_unread(&|_| true), None);
}

#[test]
fn clones_are_independent_and_default_is_empty() {
    let queue = queue_with(&["a.md"]);
    let mut clone = queue.clone();
    assert_eq!(queue, clone);
    clone.enqueue(PathBuf::from("b.md"));
    assert_eq!(queue.paths(), vec![PathBuf::from("a.md")]);
    assert_eq!(clone.paths(), vec![PathBuf::from("a.md"), PathBuf::from("b.md")]);
    assert_eq!(ReadingQueue::default(), ReadingQueue::default());
}
