//! OI-205: the built-in template registry and its front-matter helper.

use std::collections::HashSet;

use crate::templates::{BUILTIN, after_front_matter, body};

#[test]
fn there_are_four_builtin_templates() {
    assert_eq!(BUILTIN.len(), 4);
    let ids: Vec<&str> = BUILTIN.iter().map(|template| template.id).collect();
    assert_eq!(ids, ["blank", "meeting-notes", "journal", "project-brief"]);
}

#[test]
fn ids_and_label_keys_are_unique() {
    let ids: HashSet<&str> = BUILTIN.iter().map(|template| template.id).collect();
    let keys: HashSet<&str> = BUILTIN.iter().map(|template| template.label_key).collect();
    assert_eq!(ids.len(), BUILTIN.len(), "each template needs its own id");
    assert_eq!(keys.len(), BUILTIN.len(), "each template needs its own i18n key");
}

#[test]
fn every_template_has_a_localizable_key_and_a_markdown_skeleton() {
    for template in BUILTIN {
        assert!(template.label_key.starts_with("template."), "{:?} has no i18n key", template.id);
        assert!(template.body.starts_with("---\n"), "{:?} has no leading front matter", template.id);
        let after = after_front_matter(template.body);
        assert!(after.contains('#'), "{:?} has no heading skeleton", template.id);
        assert!(!after.starts_with("---"), "{:?} leaked its front matter", template.id);
    }
}

#[test]
fn template_is_clone_debug_and_comparable() {
    let a = BUILTIN[0].clone();
    let b = BUILTIN[0].clone();
    assert_eq!(a, b);
    assert!(format!("{a:?}").contains(a.id));
}

#[test]
fn body_lookup_finds_every_id_and_nothing_else() {
    for template in BUILTIN {
        assert_eq!(body(template.id), Some(template.body));
    }
    assert_eq!(body("missing"), None);
    assert_eq!(body(""), None);
    assert_eq!(body("Meeting-notes"), None, "ids are matched exactly");
}

// ---- front-matter stripping ------------------------------------------------

#[test]
fn strips_a_leading_lf_front_matter_block() {
    let source = "---\ntitle: Example\ntags: [a, b]\n---\n# Heading\n\nBody.\n";
    assert_eq!(after_front_matter(source), "# Heading\n\nBody.\n");
}

#[test]
fn strips_a_crlf_block_and_keeps_the_crlf_body() {
    let source = "---\r\ntitle: Example\r\n---\r\n# Heading\r\n\r\nBody.\r\n";
    assert_eq!(after_front_matter(source), "# Heading\r\n\r\nBody.\r\n");
}

#[test]
fn a_body_without_front_matter_is_returned_whole() {
    let plain = "# Heading\n\nBody.\n";
    assert_eq!(after_front_matter(plain), plain);
    // A dash line that is not the first line, and a first line with extra
    // text, are content rather than a front-matter block.
    let list = "- item\n---\nnot front matter\n";
    assert_eq!(after_front_matter(list), list);
    let text = "--- title\nBody.\n";
    assert_eq!(after_front_matter(text), text);
}

#[test]
fn an_unclosed_front_matter_block_is_not_stripped() {
    let source = "---\ntitle: Example\n# Heading\n";
    assert_eq!(after_front_matter(source), source);
}

#[test]
fn a_dot_close_and_longer_dash_runs_close_the_block() {
    assert_eq!(after_front_matter("---\na: b\n...\n# H\n"), "# H\n");
    assert_eq!(after_front_matter("---\na: b\n-----\n# H\n"), "# H\n");
}

#[test]
fn a_bom_and_trailing_whitespace_on_delimiters_are_tolerated() {
    assert_eq!(after_front_matter("\u{feff}---  \ntitle: x\n---  \n# H\n"), "# H\n");
    assert_eq!(after_front_matter("---\r\ntitle: x\r\n---   \r\n# H\r\n"), "# H\r\n");
}

#[test]
fn an_empty_front_matter_block_yields_the_rest() {
    assert_eq!(after_front_matter("---\n---\n# H\n"), "# H\n");
    assert_eq!(after_front_matter("---\n---\n"), "");
}
