//! Renderer tests: the real fixtures parsed by `lmdv-md`, rendered into a
//! `rune::Runtime`, then read back from the element tree (roles, labels, keys,
//! text) the way `--tree` does.

use std::cell::Cell;
use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;

use lmdv_md::MdDoc;
use rune::Cx;
use rune::runtime::ElementInfo;
use rune_kit::markdown::MarkdownStyle;

use crate::{
    AllClosed, DocLabels, DocTheme, Highlight, HighlightKind, LinkWire, MathImage, MathResolver, NoImages, NoMath,
    RenderOptions, render, render_bounded, render_bounded_bytes,
};

const FEATURES: &str = include_str!("../../../tests/fixtures/test-features.md");
const MATH: &str = include_str!("../../../tests/fixtures/commonmark-math.md");

#[derive(Clone)]
struct Scene {
    doc: MdDoc,
    theme: DocTheme,
    style: MarkdownStyle,
    width: f32,
    open_details: bool,
    with_math: bool,
    with_images: bool,
    link_calls: Option<Rc<Cell<usize>>>,
    highlights: Vec<Highlight>,
}

/// A math resolver that draws every formula as a small red square.
struct SquareMath;

impl MathResolver for SquareMath {
    fn inline(&self, _tex: &str, _size_pt: f32) -> Option<MathImage> {
        Some(square())
    }

    fn display(&self, _tex: &str, _size_pt: f32) -> Option<MathImage> {
        Some(square())
    }
}

fn square() -> MathImage {
    let pixels = rune::Pixels::new();
    pixels.set(2, 2, vec![255; 16]);
    MathImage::new(pixels, 24.0, 12.0, 0.0)
}

static SQUARE: SquareMath = SquareMath;
static CLOSED: AllClosed = AllClosed;
static SQUARE_IMAGES: SquareImages = SquareImages;

/// Resolves every picture to an 8 by 4 square, so an inline image draws.
struct SquareImages;

impl crate::ImageResolver for SquareImages {
    fn resolve(&self, _src: &str, _alt: &str, _title: &str) -> Option<rune::Image> {
        static PICTURE: std::sync::OnceLock<std::sync::Arc<rune::Image>> = std::sync::OnceLock::new();
        let picture = PICTURE.get_or_init(|| {
            let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
            let handle = cache.rgba(8, 4, vec![0x80; 8 * 4 * 4]);
            handle.wait().expect("the fixture decodes");
            std::sync::Arc::new(handle)
        });
        Some((**picture).clone())
    }
}

struct AllOpen;

impl crate::DetailsState for AllOpen {
    fn is_open(&self, _key: &str) -> bool {
        true
    }
}

static OPEN: AllOpen = AllOpen;

impl Scene {
    fn new(source: &str) -> Self {
        Self {
            doc: lmdv_md::parse(source),
            theme: DocTheme::neutral(false),
            style: MarkdownStyle::neutral(false),
            width: 760.0,
            open_details: false,
            with_math: false,
            with_images: false,
            link_calls: None,
            highlights: Vec::new(),
        }
    }

    fn math(mut self) -> Self {
        self.with_math = true;
        self
    }

    /// Resolves every picture to a small square, so an inline image draws.
    fn images(mut self) -> Self {
        self.with_images = true;
        self
    }

    /// Paints source ranges over the rendered text.
    fn highlights(mut self, highlights: impl IntoIterator<Item = Highlight>) -> Self {
        self.highlights = highlights.into_iter().collect();
        self
    }

    fn details(mut self, open: bool) -> Self {
        self.open_details = open;
        self
    }

    fn dark(mut self) -> Self {
        self.theme = DocTheme::neutral(true);
        self
    }

    /// The document labels of `id`, without switching the process locale.
    fn localized(mut self, id: &str) -> Self {
        let locale = lmdv_i18n::find_locale(id).unwrap_or_else(|| panic!("unknown locale {id}"));
        self.theme.labels = DocLabels::localized_in(locale);
        self
    }

    fn links(mut self, calls: Rc<Cell<usize>>) -> Self {
        self.link_calls = Some(calls);
        self
    }

    fn runtime(&self) -> rune::Runtime<Scene> {
        fn view(scene: &Scene, _: &mut Cx<Scene>) -> rune::El {
            let math: &dyn MathResolver = if scene.with_math { &SQUARE } else { &NoMath };
            let images: &dyn crate::ImageResolver = if scene.with_images { &SQUARE_IMAGES } else { &NoImages };
            let mut opts = RenderOptions::new(scene.width, &scene.style, math, images);
            opts.details = Some(if scene.open_details { &OPEN } else { &CLOSED });
            opts = opts.highlights(scene.highlights.clone());
            if let Some(calls) = &scene.link_calls {
                let calls = calls.clone();
                let wire: LinkWire = Rc::new(move |e| {
                    calls.set(calls.get() + 1);
                    e
                });
                opts = opts.link_wire(wire);
            }
            render(&scene.doc, &scene.theme, &opts)
        }
        rune::Runtime::new(
            Scene {
                doc: self.doc.clone(),
                theme: self.theme.clone(),
                style: self.style.clone(),
                width: self.width,
                open_details: self.open_details,
                with_math: self.with_math,
                with_images: self.with_images,
                link_calls: self.link_calls.clone(),
                highlights: self.highlights.clone(),
            },
            view,
            (self.width, 4000.0),
            rune::Env::new(true, 1.0),
        )
    }

    fn render(&self) -> ElTree {
        let mut runtime = self.runtime();
        runtime.frame(0.0);
        ElTree { elements: runtime.elements() }
    }
}

struct ElTree {
    elements: Vec<ElementInfo>,
}

impl ElTree {
    fn has_key(&self, key: &str) -> bool {
        self.elements.iter().any(|e| e.key.as_deref() == Some(key))
    }

    fn by_key(&self, key: &str) -> Option<&ElementInfo> {
        self.elements.iter().find(|e| e.key.as_deref() == Some(key))
    }

    fn texts(&self) -> Vec<&str> {
        self.elements.iter().filter_map(|e| e.text.as_deref()).collect()
    }

    fn has_text(&self, needle: &str) -> bool {
        self.texts().iter().any(|text| text.contains(needle))
    }

    fn headings(&self) -> Vec<(&str, Option<String>, u32)> {
        self.elements
            .iter()
            .filter(|e| e.role == "heading")
            .map(|e| (e.text.as_deref().unwrap_or(""), e.key.clone(), e.level.unwrap_or(0)))
            .collect()
    }

    /// The paint-only highlights Rune reports after their text elements.
    fn marks(&self) -> Vec<&ElementInfo> {
        self.elements.iter().filter(|e| e.role == "mark").collect()
    }

    fn mark_labels(&self) -> Vec<&str> {
        self.marks().iter().filter_map(|e| e.label.as_deref()).collect()
    }

    /// Every element except the paint-only marks: the tree a reader sees,
    /// including rects, text and colours.
    fn snapshot(&self) -> String {
        self.elements
            .iter()
            .filter(|e| e.role != "mark")
            .map(|e| {
                format!(
                    "{}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}",
                    e.path, e.key, e.role, e.label, e.text, e.rect, e.fill, e.text_color
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[test]
fn features_renders_headings_paragraphs_tables_and_code() {
    let scene = Scene::new(FEATURES);
    let tree = scene.render();
    let headings = tree.headings();
    assert_eq!(headings[0].0, "Test document — lmdv");
    assert_eq!(headings[0].1.as_deref(), Some("h0"));
    assert_eq!(headings[1].0, "Basic formatting");
    assert_eq!(headings[1].1.as_deref(), Some("h1"));
    assert_eq!(headings[1].2, 2);
    assert_eq!(headings.len(), scene.doc.headings.len());

    assert!(tree.has_text("This document exercises every feature of the viewer."));
    assert!(tree.has_text("Text in bold, italic, strikethrough, inline code and an external link."));

    // GFM table cells and the header.
    for cell in ["System", "Role", "Notes", "Legacy PIM", "Akeneo", "Azure Service Bus", "Middleware"] {
        assert!(tree.has_text(cell), "missing table cell {cell:?}");
    }
    assert!(tree.elements.iter().any(|e| e.role == "table" && e.label.as_deref().unwrap_or("").contains("System")));

    // Code blocks keep their source, language label and copy action.
    assert!(tree.has_text("export async function openFile(path: string): Promise<void> {"));
    assert!(tree.has_text("typescript"));
    assert!(tree.has_text("python"));
    assert!(tree.has_key("copy-code:0"), "the first code block's copy action names it by position");
}

#[test]
fn every_code_block_copies_its_own_text() {
    // M-13: top level, nested in a quote and duplicated blocks each get their
    // own destination, numbered in the model's drawing order.
    let scene = Scene::new(concat!(
        "```rust\nlet top = 1;\n```\n\n",
        "> ```rust\n> let quoted = 2;\n> ```\n\n",
        "```\nlet top = 1;\n```\n",
    ));
    let tree = scene.render();
    let texts = scene.doc.code_texts();
    assert_eq!(texts.len(), 3);
    for index in 0..texts.len() {
        assert!(tree.has_key(&format!("copy-code:{index}")), "code block {index} has no copy action");
    }
    assert!(!tree.has_key(&format!("copy-code:{}", texts.len())), "there is no block past the last one");
    assert!(!tree.has_key("copy-code:code"), "the old ambiguous key is gone");
}

#[test]
fn every_top_level_block_has_its_source_key() {
    let scene = Scene::new(FEATURES);
    let tree = scene.render();
    for index in 0..scene.doc.blocks.len() {
        let key = scene.doc.block_key(index).expect("a key per block");
        assert!(tree.has_key(key), "block {index} ({key}) is not in the tree");
    }
    for heading in 0..scene.doc.headings.len() {
        let key = crate::heading_key(heading);
        assert!(tree.has_key(&key), "heading key {key} is missing");
    }
}

#[test]
fn math_falls_back_to_tex_without_a_resolver() {
    let scene = Scene::new(FEATURES);
    let tree = scene.render();
    assert!(tree.has_text("E = mc^2"), "an inline formula shows its TeX");
    assert!(tree.has_text("\\sqrt{a^2 + b^2}"));
    assert!(tree.has_text("\\int_{-\\infty}^{\\infty} e^{-x^2}\\,dx = \\sqrt{\\pi}"));
    let math: Vec<_> = tree.elements.iter().filter(|e| e.role == "math").collect();
    assert_eq!(math.len(), 3, "three display formulas");
    for block in math {
        assert!(block.label.as_deref().unwrap_or("").starts_with("Math: "));
    }
}

#[test]
fn callouts_are_labelled_cards_with_their_bodies() {
    let scene = Scene::new(FEATURES);
    let tree = scene.render();
    let notes: Vec<_> = tree.elements.iter().filter(|e| e.role == "note").collect();
    let labels: Vec<_> = notes.iter().filter_map(|e| e.label.as_deref()).collect();
    for title in ["Note", "Tip", "Important", "Warning", "Caution"] {
        assert!(labels.contains(&title), "missing callout {title}: {labels:?}");
    }
    assert!(tree.has_text("Useful information that users should know, even when skimming."));
    assert!(tree.has_text("Advises about risks or negative outcomes of certain actions."));
}

#[test]
fn footnotes_get_entries_and_reference_links() {
    let scene = Scene::new(FEATURES);
    let tree = scene.render();
    assert!(tree.has_key("fn-1"));
    assert!(tree.has_key("fn-note"));
    assert!(tree.has_key(crate::FOOTNOTES_KEY));
    assert!(tree.has_key("fn:1"), "the inline reference is a link");
    assert!(tree.has_key("fn:note"));
    assert!(tree.has_key("fnref:1"));
    assert!(tree.has_text("The first footnote, with emphasis and a link."));
    assert!(tree.has_text("Named footnotes work too."));
    let first = tree.by_key("fn-1").expect("the first footnote's entry");
    assert_eq!(first.role, "listitem");
    assert_eq!(first.label.as_deref(), Some("Footnote 1"));
}

#[test]
fn document_labels_localize_the_accessibility_tree() {
    let italian = Scene::new(FEATURES).math().localized("it");
    let tree = italian.render();
    let first = tree.by_key("fn-1").expect("the first footnote's entry");
    assert_eq!(first.label.as_deref(), Some("Nota a piè di pagina 1"));
    let math: Vec<_> = tree.elements.iter().filter(|e| e.role == "math").collect();
    assert_eq!(math.len(), 3, "three display formulas");
    for block in &math {
        let label = block.label.as_deref().unwrap_or("");
        assert!(label.starts_with("Formula: "), "the formula's TeX stays after the label: {label}");
    }
    assert!(
        math.iter().any(|e| e.label.as_deref().is_some_and(|l| l.contains("\\int_{-\\infty}^{\\infty} e^{-x^2}\\,dx"))),
        "the TeX is preserved in the accessible name"
    );

    let chinese = Scene::new(FEATURES).localized("zh-CN").render();
    let first = chinese.by_key("fn-1").expect("the first footnote's entry");
    assert_eq!(first.label.as_deref(), Some("脚注 1"));

    // The English defaults are byte-identical to the labels of earlier releases.
    let english = Scene::new(FEATURES).math().localized("en");
    let tree = english.render();
    assert_eq!(tree.by_key("fn-1").and_then(|e| e.label.as_deref()), Some("Footnote 1"));
    assert!(
        tree.elements
            .iter()
            .filter(|e| e.role == "math")
            .all(|e| { e.label.as_deref().is_some_and(|l| l.starts_with("Math: ")) })
    );
}

#[test]
fn mermaid_draws_or_falls_back_to_its_source() {
    let scene = Scene::new(FEATURES);
    let tree = scene.render();
    // The valid diagram draws through rune-mermaid.
    let valid = tree.by_key("b12").expect("the valid diagram's block");
    assert_eq!(valid.role, "group");
    assert!(tree.has_key("diagram"), "the diagram itself is drawn");
    let diagram = tree.by_key("diagram").expect("diagram");
    assert_eq!(diagram.role, "figure");
    // The invalid one keeps its source and a notice that now names the reason.
    assert!(tree.has_text("This is not valid") || tree.has_text("this is not valid mermaid {{{"));
    assert!(tree.has_text("flowchart LR"), "the invalid source stays visible");
    let banner = tree
        .texts()
        .into_iter()
        .find(|text| text.starts_with("Invalid Mermaid diagram:"))
        .expect("the fallback banner");
    assert!(banner.len() > "Invalid Mermaid diagram:".len(), "the banner carries the reason: {banner}");
}

#[test]
fn an_unknown_mermaid_header_shows_its_reason_in_the_banner() {
    // M-14: an unsupported header is reported verbatim, with the source below.
    let scene = Scene::new("```mermaid\nkanban\n  todo[Task]\n```\n");
    let tree = scene.render();
    let banner = tree
        .texts()
        .into_iter()
        .find(|text| text.starts_with("Invalid Mermaid diagram:"))
        .expect("the fallback banner");
    assert!(banner.contains("unsupported diagram type"), "banner: {banner}");
    assert!(banner.contains("kanban"), "the unsupported header is named: {banner}");
    assert!(tree.has_text("todo[Task]"), "the source code block stays beneath the banner");
    assert!(!tree.has_key("diagram"), "no diagram was drawn");
}

#[test]
fn an_empty_mermaid_fence_shows_its_reason_in_the_banner() {
    // M-14: an empty fence is a local fallback with an explanatory reason.
    let scene = Scene::new("```mermaid\n```\n");
    let tree = scene.render();
    let banner = tree
        .texts()
        .into_iter()
        .find(|text| text.starts_with("Invalid Mermaid diagram:"))
        .expect("the fallback banner");
    assert!(banner.contains("diagram source is empty"), "banner: {banner}");
    assert!(!tree.has_key("diagram"), "no diagram was drawn");
}

#[test]
fn a_diagram_with_skipped_statements_still_draws() {
    // M-14: `try_render` is only an error when nothing draws; a diagram with
    // skipped statements still succeeds and must not show a fallback banner.
    let scene = Scene::new("```mermaid\nflowchart LR\n  this line is skipped\n  A[Start] --> B[End]\n```\n");
    let tree = scene.render();
    assert!(tree.has_key("diagram"), "the lenient diagram still draws");
    assert!(
        !tree.texts().iter().any(|text| text.starts_with("Invalid Mermaid diagram:")),
        "no fallback banner when a diagram drew"
    );
}

#[test]
fn an_unchanged_diagram_is_reused_by_its_source() {
    use std::cell::RefCell;

    use crate::MermaidCache;

    struct CountingCache {
        hits: Cell<usize>,
        misses: Cell<usize>,
        entries: RefCell<Vec<(String, rune::El)>>,
    }

    impl MermaidCache for CountingCache {
        fn get(&self, source: &str) -> Option<rune::El> {
            let found = self.entries.borrow().iter().find(|(key, _)| key == source).map(|(_, card)| card.clone());
            if found.is_some() {
                self.hits.set(self.hits.get() + 1);
            } else {
                self.misses.set(self.misses.get() + 1);
            }
            found
        }

        fn put(&self, source: &str, diagram: rune::El) {
            self.entries.borrow_mut().push((source.to_owned(), diagram));
        }
    }

    let source = "Before\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\nAfter\n";
    let doc = lmdv_md::parse(source);
    let theme = DocTheme::neutral(false);
    let style = MarkdownStyle::neutral(false);
    let cache = CountingCache { hits: Cell::new(0), misses: Cell::new(0), entries: RefCell::new(Vec::new()) };
    let opts = RenderOptions::new(760.0, &style, &NoMath, &NoImages).mermaid(&cache);

    let _first = render(&doc, &theme, &opts);
    assert_eq!(cache.misses.get(), 1, "one render for the source");
    assert_eq!(cache.entries.borrow().len(), 1);

    let _second = render(&doc, &theme, &opts);
    assert_eq!(cache.misses.get(), 1, "the second build never renders the same source again");
    assert!(cache.hits.get() >= 1, "it came from the cache");
    assert_eq!(cache.entries.borrow().len(), 1, "no duplicate entry");
}

#[test]
fn a_memoised_neighbour_does_not_shift_copy_destinations() {
    // M-13: a rebuilt block is numbered from the model, so blocks a memo
    // reused (here, one whose source the highlight does not overlap) cannot
    // move its copy action onto another block.
    let source = "```\nalpha\n```\n\nParagraph.\n\n```\nbeta\n```\n";
    let scene = Scene::new(source);
    let mut runtime = scene.runtime();
    runtime.frame(0.0);
    let start = source.find("beta").expect("the second block");
    runtime.state.highlights = vec![Highlight { range: start..start + 4, kind: HighlightKind::Find }];
    runtime.frame(1.0 / 60.0);

    let keys: Vec<String> = runtime
        .elements()
        .into_iter()
        .filter_map(|element| element.key)
        .filter(|key| key.starts_with("copy-code:"))
        .collect();
    assert_eq!(keys, vec!["copy-code:0".to_owned(), "copy-code:1".to_owned()]);
}

#[test]
fn html_code_blocks_number_in_the_articles_order() {
    // M-13: raw HTML's `<pre>` blocks are code blocks too; one inside an HTML
    // table cell is drawn inline and is not counted.
    let scene = Scene::new(concat!(
        "<div><p>intro</p><pre><code>a = 1;</code></pre></div>\n\n",
        "<div><pre>b = 2;</pre></div>\n\n",
        "<table><tr><td><pre>inline cell</pre></td></tr></table>\n\n",
        "```\nc = 3;\n```\n",
    ));
    let tree = scene.render();
    let texts = scene.doc.code_texts();
    assert_eq!(texts.len(), 3, "two HTML blocks and one fence: {texts:?}");
    for index in 0..texts.len() {
        assert!(tree.has_key(&format!("copy-code:{index}")), "code block {index} has its own copy action");
    }
    assert!(!tree.has_key(&format!("copy-code:{}", texts.len())));
    assert!(tree.has_text("inline cell"), "the cell's pre is inline text");
}

#[test]
fn a_broken_diagram_only_affects_that_diagram() {
    // M-34: a Mermaid failure is local; the article around it is untouched.
    let scene = Scene::new(concat!(
        "# Before\n\n",
        "Paragraph before the diagram.\n\n",
        "```mermaid\nthis is not a diagram ->\n```\n\n",
        "Paragraph after the diagram.\n",
    ));
    let tree = scene.render();
    assert!(tree.has_text("Before"));
    assert!(tree.has_text("Paragraph before the diagram."));
    assert!(tree.has_text("Paragraph after the diagram."));
    assert!(tree.has_text("this is not a diagram ->"), "the fallback keeps the diagram's source");
    assert!(!tree.headings().is_empty());
}

#[test]
fn display_math_in_a_paragraph_gets_its_own_line() {
    let scene = Scene::new(MATH);
    let tree = scene.render();
    // Block 55 is the paragraph holding `$$E=mc^2$$` inline-display.
    assert!(tree.by_key("b55").is_some(), "the paragraph block");
    let text = tree
        .elements
        .iter()
        .find(|e| e.text.as_deref().is_some_and(|t| t.contains("The famous")) && e.key.as_deref() == Some("text"))
        .expect("paragraph text");
    assert!(text.text.as_deref().unwrap_or("").contains('\n'), "the display formula has its own line");
}

/// OI-037: the accessibility tree reads the formula's TeX, never the U+FFFC object marker,
/// in the text runs a screen reader hears and in the names it builds from them.
#[test]
fn inline_math_speaks_its_tex_in_the_accessibility_tree() {
    let scene = Scene::new(MATH).math();
    let mut runtime = scene.runtime();
    runtime.frame(0.0);
    let tree = runtime.accessibility_tree();
    let mut spoken = Vec::new();
    for (_, node) in &tree.nodes {
        if let Some(value) = node.value() {
            assert!(!value.contains('\u{fffc}'), "{:?} value holds the object marker: {value:?}", node.role());
            spoken.push(value.to_owned());
        }
        if let Some(label) = node.label() {
            assert!(!label.contains('\u{fffc}'), "{:?} label holds the object marker: {label:?}", node.role());
        }
    }
    assert!(
        spoken.iter().any(|value| value.contains("Math: E = mc^2")),
        "the formula is spoken by its TeX: {spoken:?}"
    );
    let json = runtime.accessibility_json().to_string();
    assert!(!json.contains('\u{fffc}'), "no name in the tree holds the object marker: {json}");
}

#[test]
fn front_matter_is_a_collapsed_card_by_default() {
    let scene = Scene::new("---\ntitle: A page\ntags: [one, two]\n---\n\n# Body\n");
    let tree = scene.render();
    let card = tree.by_key(crate::FRONT_MATTER_KEY).expect("front-matter card");
    assert_eq!(card.role, "note");
    assert_eq!(card.label.as_deref(), Some("Front matter"));
    assert_eq!(card.expanded, Some(false));
    assert!(!tree.has_text("A page"), "closed by default");
}

#[test]
fn toc_lists_the_headings_after_it() {
    let scene = Scene::new("[TOC]\n\n# One\n\n## Two\n\n### Three\n");
    let tree = scene.render();
    assert!(tree.has_key(crate::TOC_KEY));
    let nav = tree.by_key(crate::TOC_KEY).expect("toc nav");
    assert_eq!(nav.role, "navigation");
    assert_eq!(nav.label.as_deref(), Some("Table of contents"));
    assert!(tree.has_key("toc-0"));
    assert!(tree.has_key("toc-1"));
    assert!(tree.has_key("toc-2"));
    assert!(tree.has_text("One"));
    assert!(tree.has_text("Three"));
    assert!(tree.has_key("#one"), "each entry links to its anchor");
}

#[test]
fn html_subset_renders_kbd_sup_br_and_media_placeholders() {
    let scene = Scene::new(
        "Press <kbd>Ctrl</kbd> then <br> go and x<sup>2</sup>.\n\n<video src=\"./clip.mp4\" controls></video>\n",
    );
    let tree = scene.render();
    assert!(tree.has_text("Press Ctrl then"));
    assert!(tree.has_text("video: ./clip.mp4"));
    assert!(tree.has_key("media:./clip.mp4"), "the placeholder opens the file externally");

    let italian = Scene::new("<div><video src=\"./clip.mp4\" controls></video></div>\n").localized("it").render();
    assert!(italian.has_text("Apri all'esterno"), "the media action follows the locale");
    assert!(!italian.has_text("Open externally"));
}

#[test]
fn html_figure_renders_its_caption_image_and_accessible_name() {
    let tree = Scene::new(
        "<figure><img src=\"shot.png\" alt=\"Shot\"><figcaption>Caption <strong>text</strong></figcaption></figure>\n",
    )
    .images()
    .render();
    let figure = tree.by_key("figure").expect("the figure container");
    assert_eq!(figure.role, "figure");
    assert_eq!(figure.label.as_deref(), Some("Caption text"), "the caption names the figure");
    assert!(tree.has_key("caption"), "the figcaption renders as a caption block");
    assert!(tree.has_text("Caption text"));
    assert!(
        tree.elements.iter().any(|element| element.role == "image" && element.label.as_deref() == Some("Shot")),
        "the figure keeps its contained picture"
    );
}

#[test]
fn an_inline_figure_keeps_its_image_and_caption_in_the_paragraph() {
    let tree = Scene::new(
        "Before <figure><img src=\"shot.png\" alt=\"Inline shot\"><figcaption>Caption</figcaption></figure> after\n",
    )
    .images()
    .render();
    assert!(tree.has_text("Before"));
    assert!(tree.has_text("Caption"));
    assert!(tree.has_text("after"));
    assert!(
        tree.elements.iter().any(|element| element.text.as_deref().is_some_and(|text| text.contains('\u{FFFC}'))),
        "the inline figure picture keeps its placeholder in the paragraph"
    );
}

#[test]
fn a_figure_with_pre_numbers_its_code_like_a_div() {
    let scene = Scene::new("<figure><figcaption>Cap</figcaption><pre>inside</pre></figure>\n");
    let texts = scene.doc.code_texts();
    assert_eq!(texts.len(), 1, "the code block inside a figure is counted");
    assert_eq!(texts[0], "inside");
    let tree = scene.render();
    assert!(tree.has_key("copy-code:0"));
    assert!(tree.has_text("inside"));
}

#[test]
fn no_media_keeps_the_placeholder_card_and_external_chip() {
    let tree = Scene::new("<div><video src=\"./clip.mp4\"></video></div>\n").render();
    assert!(tree.has_text("video: ./clip.mp4"), "the placeholder still names the source");
    assert!(tree.has_key("media:./clip.mp4"), "the external-open chip stays prominent");
    assert!(!tree.has_key("media-player:./clip.mp4"), "no native player was resolved");
    let card = tree.by_key("media").expect("the placeholder card");
    assert_eq!(card.role, "group");
}

#[test]
fn playback_decision_guards_failed_and_missing_and_plays_the_rest() {
    use rune::PlayerState;

    use crate::html::{PlaybackDecision, playback_decision};

    // No player, and an explicit failure, both fall back to the chip.
    assert_eq!(playback_decision(None), PlaybackDecision::Fallback);
    assert_eq!(playback_decision(Some(PlayerState::Failed("no codec".into()))), PlaybackDecision::Fallback);

    // Every other state is a healthy, drawable player — no GStreamer needed.
    for state in [PlayerState::Loading, PlayerState::Ready, PlayerState::Playing, PlayerState::Ended] {
        assert_eq!(playback_decision(Some(state.clone())), PlaybackDecision::Play, "{state:?}");
    }
}

#[test]
fn media_box_defaults_to_sixteen_by_nine_and_caps_to_the_column() {
    use crate::html::media_box;

    // Unknown size fills the column at Rune's 16:9 default.
    let (width, height) = media_box(None, 760.0);
    assert!((width - 760.0).abs() < 0.01 && (height - 760.0 * 9.0 / 16.0).abs() < 0.01, "{width} x {height}");

    // A known size keeps its aspect ratio and is capped to the column.
    let (width, height) = media_box(Some((1920, 1080)), 760.0);
    assert!((width - 760.0).abs() < 0.01 && (height - 427.5).abs() < 0.01, "{width} x {height}");
    let (width, height) = media_box(Some((320, 240)), 760.0);
    assert!((width - 320.0).abs() < 0.01 && (height - 240.0).abs() < 0.01, "{width} x {height}");
}

#[test]
fn a_resolved_media_card_is_keyed_from_src_and_keeps_the_open_chip() {
    use std::cell::RefCell;

    use crate::block::Renderer;

    struct NativeScene {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
    }

    let state = NativeScene {
        doc: lmdv_md::parse("<video src=\"./clip.mp4\"></video>\n"),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
    };
    let mut runtime = rune::Runtime::new(
        state,
        |scene: &NativeScene, _: &mut Cx<NativeScene>| {
            let opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages);
            let renderer = Renderer {
                doc: &scene.doc,
                theme: &scene.theme,
                opts: &opts,
                source_hash: 0,
                theme_hash: 0,
                current_block: Cell::new(0),
                list_depth: Cell::new(0),
                code_base: Cell::new(0),
                preview: RefCell::new(Default::default()),
                html_maps: RefCell::new((usize::MAX, Vec::new())),
                footnote_filter: None,
                source_limit: None,
            };
            // The production call site attaches the player with
            // `.video(&player, SurfaceFit::Fit)`. This test exercises the same
            // box/key/chip with an identity attach, so it constructs no Player
            // and needs no GStreamer or codecs.
            renderer.native_media_card("./clip.mp4", "video", "./clip.mp4", "", None, &[], &[], None, |frame| frame)
        },
        (760.0, 400.0),
        rune::Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    let elements = runtime.elements();
    let frame = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("media-player:./clip.mp4"))
        .expect("the video box is keyed stably from its source");
    assert!((frame.rect[2] - 760.0).abs() < 0.6, "the default 16:9 box fills the column: {:?}", frame.rect);
    assert!((frame.rect[3] - 760.0 * 9.0 / 16.0).abs() < 0.6, "the default 16:9 height: {:?}", frame.rect);
    assert!(
        elements.iter().any(|element| element.key.as_deref() == Some("media:./clip.mp4")),
        "the external-open chip survives the success branch"
    );
}

#[derive(Default)]
struct FakeMediaHooks {
    track_calls: std::cell::RefCell<Vec<(String, Vec<crate::SubtitleTrack>)>>,
    time_calls: std::cell::RefCell<Vec<(String, f64)>>,
}

struct FakeMediaResolver {
    hooks: Rc<FakeMediaHooks>,
    cues: Vec<crate::SubtitleCue>,
    selected_track: Option<usize>,
    with_player: bool,
}

impl crate::MediaResolver for FakeMediaResolver {
    fn player(&self, _src: &str, kind: crate::MediaKind) -> Option<rune::Player> {
        if !self.with_player {
            return None;
        }
        match kind {
            crate::MediaKind::Video => Some(rune::Player::file("clip.mp4")),
            crate::MediaKind::Audio => Some(rune::Player::audio("clip.mp3")),
            crate::MediaKind::Image | crate::MediaKind::Diagram => None,
        }
    }

    fn set_subtitle_tracks(&self, media_src: &str, tracks: &[crate::SubtitleTrack]) {
        self.hooks.track_calls.borrow_mut().push((media_src.to_owned(), tracks.to_vec()));
    }

    fn active_subtitle_cues(&self, media_src: &str, time_secs: f64) -> Vec<crate::SubtitleCue> {
        self.hooks.time_calls.borrow_mut().push((media_src.to_owned(), time_secs));
        self.cues.clone()
    }

    fn selected_subtitle_track(&self, _media_src: &str) -> Option<usize> {
        self.selected_track
    }
}

struct FakeMediaScene {
    doc: MdDoc,
    theme: DocTheme,
    style: MarkdownStyle,
    resolver: FakeMediaResolver,
}

fn render_with_fake_media(
    source: &str,
    cues: Vec<crate::SubtitleCue>,
    selected_track: Option<usize>,
    with_player: bool,
) -> (ElTree, Rc<FakeMediaHooks>) {
    let hooks = Rc::new(FakeMediaHooks::default());
    let state = FakeMediaScene {
        doc: lmdv_md::parse(source),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
        resolver: FakeMediaResolver { hooks: hooks.clone(), cues, selected_track, with_player },
    };
    let mut runtime = rune::Runtime::new(
        state,
        |scene: &FakeMediaScene, _: &mut Cx<FakeMediaScene>| {
            let opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages).media(&scene.resolver);
            render(&scene.doc, &scene.theme, &opts)
        },
        (760.0, 4000.0),
        rune::Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    (ElTree { elements: runtime.elements() }, hooks)
}

#[test]
fn media_tracks_are_filtered_and_active_cues_overlay_the_player() {
    let source = "<div><video src=\"./clip.mp4\"><track kind=\"subtitles\" src=\"en.vtt\" srclang=\"en\" label=\"English\" default><track kind=\"metadata\" src=\"meta.vtt\"><track kind=\"captions\" src=\"fr.vtt\" srclang=\"fr\" label=\"Français\"><track src=\"bare.vtt\"></video></div>\n";
    let cues = vec![
        crate::SubtitleCue {
            text: "Hello".into(),
            align: crate::SubtitleAlign::Center,
            ..crate::SubtitleCue::plain(String::new())
        },
        crate::SubtitleCue {
            text: "world".into(),
            align: crate::SubtitleAlign::Left,
            line_percent: Some(80.0),
            ..crate::SubtitleCue::plain(String::new())
        },
    ];
    let (tree, hooks) = render_with_fake_media(source, cues, Some(0), true);

    let calls = hooks.track_calls.borrow();
    let (media_src, tracks) = calls.last().expect("the media element tells the resolver its tracks");
    assert_eq!(media_src, "./clip.mp4");
    assert_eq!(tracks.len(), 3, "metadata tracks are dropped and empty kinds kept");
    assert_eq!(tracks[0].src, "en.vtt");
    assert_eq!(tracks[0].kind, "subtitles");
    assert_eq!(tracks[0].language, "en");
    assert_eq!(tracks[0].label, "English");
    assert!(tracks[0].default);
    assert_eq!(tracks[1].src, "fr.vtt");
    assert_eq!(tracks[1].kind, "captions");
    assert_eq!(tracks[1].language, "fr");
    assert!(!tracks[1].default);
    assert_eq!(tracks[2].src, "bare.vtt");
    assert_eq!(tracks[2].kind, "");
    assert!(!tracks[2].default);

    let times = hooks.time_calls.borrow();
    let (time_src, time) = times.last().expect("active_subtitle is asked at the player time");
    assert_eq!(time_src, "./clip.mp4");
    assert!(time.is_finite() && time.abs() < 0.001, "player time at rest: {time}");

    let first = tree.by_key("media-subtitle:./clip.mp4:0").expect("first cue overlays the frame");
    assert!(tree.has_text("Hello"), "the first cue text is drawn");
    let second = tree.by_key("media-subtitle:./clip.mp4:1").expect("second cue overlays the frame");
    assert!(tree.has_text("world"), "the second cue text is drawn");
    assert!(
        second.rect[1] < first.rect[1],
        "line:80% sits above the default bottom line: {:?} vs {:?}",
        first.rect,
        second.rect
    );
    let frame = tree.by_key("media-frame:./clip.mp4").expect("the frame owns the overlay");
    assert!(tree.has_key("media-player:./clip.mp4"));
    assert!(tree.has_key("media:./clip.mp4"), "the external-open chip stays");
    assert!(
        first.rect[0] >= frame.rect[0] && first.rect[0] + first.rect[2] <= frame.rect[0] + frame.rect[2] + 0.5,
        "cue stays inside the frame horizontally: {:?} in {:?}",
        first.rect,
        frame.rect
    );
    assert!(tree.has_key("media-subtitle-tracks:./clip.mp4"), "multiple tracks get selector chips");
    assert_eq!(
        tree.by_key("media-subtitle-track:./clip.mp4:0").and_then(|element| element.text.as_deref()),
        Some("English")
    );
    assert_eq!(
        tree.by_key("media-subtitle-track:./clip.mp4:1").and_then(|element| element.text.as_deref()),
        Some("Français")
    );
    assert_eq!(
        tree.by_key("media-subtitle-track:./clip.mp4:2").and_then(|element| element.text.as_deref()),
        Some("bare.vtt")
    );
}

#[test]
fn styled_placed_subtitle_cue_uses_spans_alignment_and_placement() {
    let source = "<div><video src=\"./clip.mp4\"><track kind=\"subtitles\" src=\"en.vtt\" default></video></div>\n";
    let cue = crate::SubtitleCue {
        text: "Bold it".into(),
        spans: vec![
            crate::SubtitleSpan { range: 0..4, style: crate::SubtitleStyle::Bold },
            crate::SubtitleSpan { range: 5..7, style: crate::SubtitleStyle::Italic },
        ],
        align: crate::SubtitleAlign::Right,
        line_percent: Some(20.0),
        position_percent: Some(90.0),
        size_percent: Some(50.0),
    };
    let (tree, _) = render_with_fake_media(source, vec![cue], Some(0), true);
    let element = tree.by_key("media-subtitle:./clip.mp4").expect("single cue keeps the stable key");
    assert!(tree.has_text("Bold it"), "the styled cue text is drawn");
    let frame = tree.by_key("media-frame:./clip.mp4").expect("the frame");
    assert!(element.rect[0] >= frame.rect[0], "positioned inside the frame: {:?}", element.rect);
    assert!(
        element.rect[1] >= frame.rect[1] && element.rect[1] <= frame.rect[1] + frame.rect[3] * 0.4,
        "near the top line: {:?}",
        element.rect
    );
    assert!(!tree.has_key("media-subtitle-tracks:./clip.mp4"), "one track needs no selector");
}

#[test]
fn absent_media_cues_and_placeholders_draw_no_subtitle_element() {
    let source = "<div><video src=\"./clip.mp4\"><track kind=\"subtitles\" src=\"en.vtt\" default></video></div>\n";

    let (empty, hooks) = render_with_fake_media(source, Vec::new(), None, true);
    assert!(!hooks.time_calls.borrow().is_empty(), "the renderer still asks for cues at the player time");
    assert!(empty.has_key("media-player:./clip.mp4"));
    assert!(empty.has_key("media:./clip.mp4"));
    assert!(!empty.has_key("media-subtitle:./clip.mp4"), "no active cue draws no subtitle element");

    let (placeholder, placeholder_hooks) =
        render_with_fake_media(source, vec![crate::SubtitleCue::plain("hidden".into())], None, false);
    assert!(!placeholder_hooks.track_calls.borrow().is_empty(), "tracks are still described to the resolver");
    assert!(placeholder_hooks.time_calls.borrow().is_empty(), "no player means no cue query");
    assert!(placeholder.has_key("media:./clip.mp4"), "the placeholder card keeps its external chip");
    assert!(!placeholder.has_key("media-player:./clip.mp4"));
    assert!(!placeholder.has_key("media-subtitle:./clip.mp4"));
}

#[test]
fn a_task_list_renders_checkboxes_with_item_labels() {
    let scene = Scene::new("- [x] done item\n- [ ] open item\n");
    let tree = scene.render();
    let boxes: Vec<_> = tree.elements.iter().filter(|e| e.role == "checkbox").collect();
    assert_eq!(boxes.len(), 2);
    assert_eq!(boxes[0].label.as_deref(), Some("done item"));
    assert_eq!(boxes[1].label.as_deref(), Some("open item"));
    let list = tree.by_key("list").expect("list container");
    assert_eq!(list.role, "list");
    let items: Vec<_> = tree.elements.iter().filter(|e| e.role == "listitem").collect();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].level, None);
}

#[test]
fn a_second_commit_keeps_every_key() {
    let scene = Scene::new(FEATURES);
    let mut runtime = scene.runtime();
    runtime.frame(0.0);
    let first: Vec<_> = runtime.elements().into_iter().filter_map(|e| e.key).collect();
    runtime.invalidate();
    runtime.frame(1.0 / 60.0);
    let second: Vec<_> = runtime.elements().into_iter().filter_map(|e| e.key).collect();
    assert_eq!(first, second, "memoised blocks keep the keys they were built with");
    assert!(first.iter().any(|key| key == "b0"));
    assert!(first.iter().any(|key| key == "h0"));
}

#[test]
fn an_empty_document_renders_an_empty_article() {
    let scene = Scene::new("");
    let tree = scene.render();
    assert!(tree.by_key(crate::DOC_KEY).is_some());
    assert!(tree.headings().is_empty());
}

#[test]
fn an_open_front_matter_card_shows_the_entries() {
    let scene = Scene::new("---\ntitle: A page\ntags: [one, two]\n---\n\n# Body\n").details(true);
    let tree = scene.render();
    let card = tree.by_key(crate::FRONT_MATTER_KEY).expect("front-matter card");
    assert_eq!(card.expanded, Some(true));
    assert!(tree.has_text("title"));
    assert!(tree.has_text("A page"));
    assert!(tree.has_text("one"));
    assert!(tree.has_text("two"));
}

#[test]
fn a_math_resolver_draws_images_instead_of_tex() {
    let scene = Scene::new("Inline $E = mc^2$ and \n\n$$\\sqrt{2}$$\n").math();
    let tree = scene.render();
    assert!(!tree.has_text("E = mc^2"), "the formula is an image, not its TeX");
    assert!(!tree.has_text("\\sqrt{2}"));
    assert!(tree.elements.iter().any(|e| e.role == "math"));
}

#[test]
fn a_missing_image_keeps_its_alt_text_and_source() {
    let scene = Scene::new(FEATURES);
    let tree = scene.render();
    let missing = tree
        .elements
        .iter()
        .find(|e| e.role == "image" && e.label.as_deref() == Some("Test image"))
        .expect("the missing image's placeholder names its alt");
    assert_eq!(missing.label.as_deref(), Some("Test image"));
}

#[test]
fn a_link_wire_is_invoked_for_each_linked_text() {
    let calls = Rc::new(Cell::new(0));
    let scene = Scene::new(FEATURES).links(calls.clone());
    let tree = scene.render();
    assert!(calls.get() > 0, "the app's wiring ran");
    assert!(tree.has_key("https://www.anthropic.com"));
    assert!(tree.has_key("./nested/deeper.md"));
    let links: Vec<_> = tree.elements.iter().filter(|e| e.role == "link").collect();
    assert!(links.iter().any(|e| e.key.as_deref() == Some("fn:1")));
}

#[test]
fn an_inline_picture_is_a_preview_link_when_the_link_wire_is_set() {
    let calls = Rc::new(Cell::new(0));
    let scene = Scene::new("Before ![Alt](./pic.png) after\n").links(calls).images();
    let tree = scene.render();
    let link = tree
        .elements
        .iter()
        .find(|element| element.key.as_deref().is_some_and(|key| key.starts_with("image:")))
        .expect("the drawn picture is a preview link");
    assert_eq!(link.key.as_deref(), Some("image:b0:0"), "block key and object index");
    assert_eq!(link.label.as_deref(), Some("Alt"), "the link is named by the alt text");
}

#[test]
fn a_missing_inline_image_without_alt_shows_its_source() {
    // M-25: the inline placeholder names the source when there is no alt,
    // exactly as a block image does.
    let tree = Scene::new("Before ![](./missing.png) and ![]() after\n").render();
    assert!(tree.has_text("./missing.png"), "{:?}", tree.texts());
    assert!(!tree.has_text("Image"), "the generic label is not used when a source exists");
}

#[test]
fn an_open_html_details_card_shows_its_body() {
    let scene = Scene::new("<details><summary>More</summary>Hidden body</details>\n").details(true);
    let tree = scene.render();
    let card = tree.by_key("details").expect("the details card");
    assert_eq!(card.role, "note");
    assert_eq!(card.expanded, Some(true));
    assert!(tree.has_text("Hidden body"));
}

#[test]
fn a_tables_header_row_is_keyed_and_sticky() {
    let scene = Scene::new("| a | b |\n| - | - |\n| 1 | 2 |\n");
    let tree = scene.render();
    let head = tree.by_key("head").expect("the header row");
    assert_eq!(head.role, "row");
    let table = tree.by_key("table").expect("the table");
    assert_eq!(table.role, "table");
}

// ---- column widths (M-06, OI-138) ----------------------------------------

fn body_style() -> rune::TextStyle {
    crate::DocTheme::neutral(false).body
}

#[test]
fn a_long_word_widens_its_column_past_the_cap_and_the_table_scrolls() {
    let word = "word".repeat(40);
    let tree = Scene::new(&format!("| A | B |\n| - | - |\n| {word} | short |\n")).render();
    let word_width = rune::text::measure(&word, &[], body_style(), None).0;
    assert!(word_width > 360.0, "the fixture word is wider than the wrapped-column cap: {word_width}");

    let scroll = tree.by_key("scroll").expect("a table whose word cannot wrap scrolls inside the column");
    let table = tree.by_key("table").expect("the article's table");
    assert!(
        table.rect[2] >= word_width + 16.0,
        "the column holds its longest word plus padding: {} for a {word_width} pt word",
        table.rect[2]
    );
    assert!(
        table.rect[2] > scroll.rect[2] + 0.5,
        "the table overflows the reading column and scrolls: {} in {}",
        table.rect[2],
        scroll.rect[2]
    );

    let text = tree.elements.iter().find(|e| e.text.as_deref() == Some(word.as_str())).expect("the cell's text");
    assert!(text.rect[2] >= word_width, "the drawn line is as wide as the word: {} for {word_width}", text.rect[2]);
    assert!(
        text.rect[0] + text.rect[2] <= table.rect[0] + table.rect[2] + 0.5,
        "the word stays inside the table: {} past {}",
        text.rect[0] + text.rect[2],
        table.rect[0] + table.rect[2]
    );
}

#[test]
fn a_long_code_word_widens_its_table_column_in_the_monospace_face() {
    let token = "open_path_placed/attach_document_placed".repeat(3);
    let tree = Scene::new(&format!("| A | B |\n| - | - |\n| `{token}` | short |\n")).render();
    let body = body_style();
    let code = rune::TextStyle { size: body.size * 0.9, ..body.mono() };
    let token_width = rune::text::measure(&token, &[], code, None).0;
    assert!(token_width > 360.0, "the fixture token is wider than the wrapped-column cap: {token_width}");

    let scroll = tree.by_key("scroll").expect("a table whose code token cannot wrap scrolls inside the column");
    let table = tree.by_key("table").expect("the article's table");
    assert!(
        table.rect[2] >= token_width + 16.0,
        "the column holds the token in the monospace face plus padding: {} for {token_width}",
        table.rect[2]
    );
    assert!(
        table.rect[2] > scroll.rect[2] + 0.5,
        "the table overflows the reading column and scrolls: {} in {}",
        table.rect[2],
        scroll.rect[2]
    );

    let text = tree.elements.iter().find(|e| e.text.as_deref() == Some(token.as_str())).expect("the cell's text");
    assert!(text.rect[2] >= token_width, "the drawn line is as wide as the token: {} for {token_width}", text.rect[2]);
    assert!(
        text.rect[0] + text.rect[2] <= table.rect[0] + table.rect[2] + 0.5,
        "the token stays inside the table: {} past {}",
        text.rect[0] + text.rect[2],
        table.rect[0] + table.rect[2]
    );
}

#[test]
fn a_floor_above_a_columns_share_shrinks_the_other_columns_instead_of_scrolling() {
    // The code token sets a floor above its proportional share, while the two
    // wrapping text columns have huge natural widths. The table's floors fit
    // the 760 pt width, so it must shrink the wrappable columns and stay inside
    // the column instead of spilling over by the floor correction.
    let token = "settings.waterUsageToDrainFlush";
    let prose = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
    let tree =
        Scene::new(&format!("| Key | Notes | More |\n| - | - | - |\n| `{token}` | {prose} | {prose} |\n")).render();
    assert!(
        tree.by_key("scroll").is_none(),
        "the table whose floors fit the column must not grow a horizontal scroller"
    );
    let body = body_style();
    let code = rune::TextStyle { size: body.size * 0.9, ..body.mono() };
    let token_width = rune::text::measure(token, &[], code, None).0;
    let table = tree.by_key("table").expect("the article's table");
    assert!(table.rect[2] <= 758.5, "the table fits the 760 pt reading width: {}", table.rect[2]);
    let first = tree.by_key("c0").expect("the first column");
    assert!(
        first.rect[2] >= token_width + 16.0,
        "the floor still fits the code token: {} for {token_width}",
        first.rect[2]
    );
    let second = tree.by_key("c1").expect("the second column");
    let third = tree.by_key("c2").expect("the third column");
    assert!(
        (first.rect[2] + second.rect[2] + third.rect[2] - 758.0).abs() < 0.5,
        "the floors and the remaining columns exactly fill the available width"
    );
}

#[test]
fn every_paragraph_text_reaches_the_tree() {
    for source in [FEATURES, MATH] {
        let scene = Scene::new(source);
        let tree = scene.render();
        let mut checked = 0;
        for block in &scene.doc.blocks {
            let lmdv_md::Block::Para(inline) = block else { continue };
            let needle = inline.text.split(lmdv_md::OBJECT_CHAR).next().unwrap_or_default().trim();
            if needle.is_empty() {
                continue;
            }
            checked += 1;
            assert!(tree.has_text(needle), "paragraph text is missing from the tree: {needle:?}");
        }
        assert!(checked > 3, "the fixture has paragraphs to check");
    }
}

#[test]
fn nested_list_and_quote_text_is_drawn() {
    let tree = Scene::new(MATH).render();
    for phrase in ["First item", "Second item", "A quote", "and the quote goes on.", "lmdv shows the formula"] {
        assert!(tree.has_text(phrase), "missing {phrase:?}");
    }
}

#[test]
fn no_object_placeholder_reaches_the_drawn_text() {
    for source in [FEATURES, MATH] {
        let scene = Scene::new(source);
        let tree = scene.render();
        for text in tree.texts() {
            assert!(!text.contains(lmdv_md::OBJECT_CHAR), "a placeholder is drawn: {text:?}");
        }
    }
}

#[test]
fn a_picture_chooses_its_source_by_scheme() {
    use std::cell::RefCell;

    struct Recording(RefCell<Vec<String>>);
    impl crate::ImageResolver for Recording {
        fn resolve(&self, src: &str, _alt: &str, _title: &str) -> Option<rune::Image> {
            self.0.borrow_mut().push(src.to_owned());
            None
        }
    }

    let source = "<picture>\n<source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png 1x\">\n<img src=\"light.png\" alt=\"Logo\">\n</picture>\n";
    let doc = lmdv_md::parse(source);
    let style = MarkdownStyle::neutral(true);
    let recording = Recording(RefCell::new(Vec::new()));
    let theme = DocTheme::neutral(true);
    let opts = RenderOptions::new(600.0, &style, &NoMath, &recording);
    render(&doc, &theme, &opts);
    assert_eq!(recording.0.borrow().as_slice(), ["dark.png"]);

    let light = Recording(RefCell::new(Vec::new()));
    let theme = DocTheme::neutral(false);
    let opts = RenderOptions::new(600.0, &style, &NoMath, &light);
    render(&doc, &theme, &opts);
    assert_eq!(light.0.borrow().as_slice(), ["light.png"]);
}

// ---- bounded block ranges (OI-235) ----------------------------------------

struct RangeScene {
    doc: MdDoc,
    theme: DocTheme,
    style: MarkdownStyle,
    range: Option<std::ops::Range<usize>>,
    limit: Option<usize>,
}

fn range_tree(source: &str, range: Option<std::ops::Range<usize>>) -> Vec<rune::runtime::ElementInfo> {
    range_tree_limited(source, range, None)
}

fn range_tree_limited(
    source: &str,
    range: Option<std::ops::Range<usize>>,
    limit: Option<usize>,
) -> Vec<rune::runtime::ElementInfo> {
    let state = RangeScene {
        doc: lmdv_md::parse(source),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
        range,
        limit,
    };
    let mut runtime = rune::Runtime::new(
        state,
        |scene: &RangeScene, _: &mut Cx<RangeScene>| {
            let opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages);
            match (scene.range.clone(), scene.limit) {
                (Some(range), Some(limit)) => render_bounded_bytes(&scene.doc, &scene.theme, &opts, range, limit),
                (Some(range), None) => render_bounded(&scene.doc, &scene.theme, &opts, range),
                (None, _) => render(&scene.doc, &scene.theme, &opts),
            }
        },
        (760.0, 4000.0),
        rune::Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    runtime.elements()
}

fn first_rule(source: &str) -> usize {
    let doc = lmdv_md::parse(source);
    doc.blocks.iter().position(|block| matches!(block, lmdv_md::Block::Rule)).expect("a top-level rule")
}

fn tree_has(elements: &[rune::runtime::ElementInfo], needle: &str) -> bool {
    elements.iter().any(|element| element.text.as_deref().is_some_and(|text| text.contains(needle)))
}

#[test]
fn a_bounded_block_range_shows_only_its_blocks_but_every_footnote() {
    let source = "# Slide one\n\nA claim with a note.[^shared]\n\n---\n\n# Slide two\n\nSlide two prose.[^shared]\n\n[^shared]: The resolved note text.\n";
    let one = range_tree(source, Some(0..first_rule(source)));
    let full = range_tree(source, None);

    assert!(tree_has(&one, "A claim with a note"), "the shown slide's prose renders");
    assert!(tree_has(&full, "Slide two prose"));
    assert!(!tree_has(&one, "Slide two prose"), "blocks outside the range are not drawn");
    // OI-235: the definition lives on slide two, outside the bounded range, yet
    // the reference on slide one resolves and its text is drawn.
    assert!(tree_has(&one, "The resolved note text"), "the footnote outside the range resolves");
    assert!(one.iter().any(|element| element.key.as_deref() == Some("fn-shared")), "the entry is keyed");
}

#[test]
fn a_definition_before_a_bounded_range_still_resolves() {
    let source = "# Definitions\n\n[^shared]: The earlier note text.\n\n---\n\n# Later\n\nA claim.[^shared]\n";
    let rule = first_rule(source);
    let later = range_tree(source, Some(rule + 1..lmdv_md::parse(source).blocks.len()));
    assert!(tree_has(&later, "A claim"), "the reference slide renders");
    assert!(tree_has(&later, "The earlier note text"), "a definition before the range resolves");
    assert!(!tree_has(&later, "Definitions"), "the earlier slide's heading is not drawn");
}

#[test]
fn a_missing_footnote_stays_literal_in_a_bounded_view() {
    let source = "# One\n\nA claim.[^gone]\n\n---\n\n# Two\n\nNothing here.\n";
    let one = range_tree(source, Some(0..first_rule(source)));
    assert!(tree_has(&one, "[^gone]"), "an undefined reference keeps its literal text");
    assert!(!one.iter().any(|element| element.key.as_deref() == Some("fn-gone")), "no entry is invented");
}

#[test]
fn a_bounded_slide_shows_a_footnote_defined_on_the_same_slide() {
    let source = "# One\n\nA claim.[^same]\n\n[^same]: The same-slide note.\n";
    let doc = lmdv_md::parse(source);
    let full = range_tree(source, Some(0..doc.blocks.len()));
    assert!(tree_has(&full, "The same-slide note"), "the same-slide definition draws");
    assert!(full.iter().any(|element| element.key.as_deref() == Some("fn-same")));
    assert!(full.iter().any(|element| element.key.as_deref() == Some("fn:same")), "the reference links to its entry");
}

#[test]
fn two_bounded_slides_each_show_only_their_own_footnote() {
    let source = concat!(
        "# One\n\nFirst claim.[^a]\n\n---\n\n",
        "# Two\n\nSecond claim.[^b]\n\n",
        "[^a]: Note A.\n[^b]: Note B.\n",
    );
    let doc = lmdv_md::parse(source);
    let rule = first_rule(source);
    let one = range_tree(source, Some(0..rule));
    let two = range_tree(source, Some(rule + 1..doc.blocks.len()));

    assert!(tree_has(&one, "First claim"), "slide one prose renders");
    assert!(tree_has(&one, "Note A"), "slide one draws its own note");
    assert!(!tree_has(&one, "Note B"), "slide one does not draw slide two's note");
    assert!(one.iter().any(|element| element.key.as_deref() == Some("fn-a")));
    assert!(!one.iter().any(|element| element.key.as_deref() == Some("fn-b")));

    assert!(tree_has(&two, "Second claim"), "slide two prose renders");
    assert!(tree_has(&two, "Note B"), "slide two draws its own note");
    assert!(!tree_has(&two, "Note A"), "slide two does not draw slide one's note");
    assert!(two.iter().any(|element| element.key.as_deref() == Some("fn-b")));
    assert!(!two.iter().any(|element| element.key.as_deref() == Some("fn-a")));
}

#[test]
fn a_bounded_slide_with_no_footnote_references_has_no_footnote_section() {
    let source =
        concat!("# One\n\nA claim.[^note]\n\n---\n\n", "# Two\n\nPlain prose.\n\n", "[^note]: The note text.\n",);
    let doc = lmdv_md::parse(source);
    let rule = first_rule(source);
    let two = range_tree(source, Some(rule + 1..doc.blocks.len()));
    assert!(tree_has(&two, "Plain prose"));
    assert!(!tree_has(&two, "The note text"), "no definition text on a slide with no references");
    assert!(
        !two.iter().any(|element| element.key.as_deref() == Some(crate::FOOTNOTES_KEY)),
        "no footnote section is drawn"
    );
    assert!(!two.iter().any(|element| element.key.as_deref() == Some("fn-note")));
}

#[test]
fn a_bounded_slide_with_only_a_missing_definition_draws_no_footnote_section() {
    let source =
        concat!("# One\n\nA claim.[^gone]\n\n---\n\n", "# Two\n\nA real note.[^ok]\n\n", "[^ok]: The real note.\n",);
    let rule = first_rule(source);
    let one = range_tree(source, Some(0..rule));
    assert!(tree_has(&one, "[^gone]"), "the missing reference stays literal");
    assert!(!one.iter().any(|element| element.key.as_deref() == Some("fn-gone")));
    assert!(
        !one.iter().any(|element| element.key.as_deref() == Some(crate::FOOTNOTES_KEY)),
        "a slide whose only reference has no definition draws no footnote section"
    );
    assert!(!tree_has(&one, "The real note"), "another slide's note is not shown");
}

#[test]
fn a_single_oversized_block_is_truncated_at_a_safe_byte_boundary() {
    let mut source = String::from("# Big\n\n");
    for _ in 0..600 {
        source.push('é');
    }
    source.push_str("TAILMARKER\n");
    let doc = lmdv_md::parse(&source);
    let limit = 121usize;
    let tree = range_tree_limited(&source, Some(0..doc.blocks.len()), Some(limit));
    let text = tree
        .iter()
        .filter_map(|element| element.text.as_deref())
        .find(|text| text.starts_with("é"))
        .expect("the paragraph is drawn");
    assert!(text.len() <= limit, "the drawn text is bounded by the byte cap: {}", text.len());
    assert!(text.len() % 2 == 0, "the cut stayed on a UTF-8 character boundary");
    assert!(text.is_char_boundary(text.len()));
    assert!(!text.contains("TAILMARKER"), "the content past the cap is not drawn");
    assert!(!tree_has(&tree, "TAILMARKER"));
}

#[test]
fn truncating_an_inline_block_keeps_spans_links_and_formulas_valid() {
    let source = "**[bold](https://example.com) and `code` and $x+y$ tail** tail tail tail tail tail tail tail tail\n";
    let doc = lmdv_md::parse(source);
    let limit = 22usize;
    let tree = range_tree_limited(source, Some(0..doc.blocks.len()), Some(limit));
    let text = tree
        .iter()
        .filter_map(|element| element.text.as_deref())
        .find(|text| text.contains("bold"))
        .expect("some paragraph text is drawn");
    assert!(text.len() <= limit, "the drawn inline text respects the cap: {text:?}");
    assert!(!tree_has(&tree, "tail tail tail tail"));
}

#[test]
fn scheme_only_images_hide_in_the_other_theme() {
    let source = "![dark logo](./dark.png#gh-dark-mode-only)\n";
    let light = Scene::new(source).render();
    assert!(!light.has_text("dark logo"), "hidden in the light theme");
    assert!(light.by_key("image").is_some(), "the block keeps its key");

    let mut scene = Scene::new(source);
    scene.theme = DocTheme::neutral(true);
    let dark = scene.render();
    assert!(dark.has_text("dark logo"), "shown in the dark theme");
}

#[test]
fn an_inline_picture_draws_once() {
    let tree = Scene::new("<picture><source srcset=\"a.png 1x\"><img src=\"a.png\" alt=\"Logo\"></picture>\n").render();
    let texts: Vec<&str> = tree.texts();
    assert_eq!(texts.iter().filter(|text| text.contains("Logo")).count(), 1, "{texts:?}");
}

#[test]
fn a_srcset_picks_the_candidate_for_the_scale() {
    use lmdv_md::SrcSetCandidate;

    let candidates = [
        SrcSetCandidate { url: "one.png".into(), descriptor: Some("1x".into()) },
        SrcSetCandidate { url: "two.png".into(), descriptor: Some("2x".into()) },
    ];
    assert_eq!(crate::block::best_candidate(&candidates, 1.0).unwrap().url, "one.png");
    assert_eq!(crate::block::best_candidate(&candidates, 2.0).unwrap().url, "two.png");
    assert_eq!(crate::block::best_candidate(&candidates, 1.5).unwrap().url, "two.png");
    assert_eq!(crate::block::best_candidate(&[], 2.0).map(|c| c.url.as_str()), None);
}

#[test]
fn the_task_control_wire_wraps_the_real_checkbox_and_carries_its_source() {
    use std::cell::RefCell;

    use crate::{RenderWires, TaskControlWire, TaskRef};

    struct Wired {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        wire: TaskControlWire,
    }

    let source = "- [ ] first\n- [x] second\n  - [ ] nested child\n";
    let doc = lmdv_md::parse(source);
    let seen: Rc<RefCell<Vec<TaskRef>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let wire: TaskControlWire = Rc::new(move |element, task: &TaskRef| {
        sink.borrow_mut().push(task.clone());
        element.key(format!("task-control-{}", task.source.start))
    });
    let scene =
        Wired { doc, theme: DocTheme::neutral(false), style: MarkdownStyle::neutral(false), wire: wire.clone() };
    let mut runtime = rune::Runtime::new(
        scene,
        |scene: &Wired, _: &mut Cx<Wired>| {
            let mut opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages);
            opts.wires = RenderWires { task_control: Some(scene.wire.clone()), ..RenderWires::default() };
            render(&scene.doc, &scene.theme, &opts)
        },
        (760.0, 1200.0),
        rune::Env::new(true, 1.0),
    );
    runtime.frame(0.0);

    let seen = seen.borrow();
    assert_eq!(seen.len(), 3, "one control per task item");
    for task in seen.iter() {
        assert_eq!(task.source.len(), 3, "the marker range came from the source map");
        assert!(
            matches!(&runtime.state.doc.source[task.source.clone()], "[ ]" | "[x]"),
            "the range points at a task marker: {:?}",
            &runtime.state.doc.source[task.source.clone()]
        );
        assert!(!task.label.is_empty());
        assert_eq!(task.block, "b0");
    }
    let boxes: Vec<ElementInfo> = runtime.elements().into_iter().filter(|element| element.role == "checkbox").collect();
    assert_eq!(boxes.len(), 3, "no transparent overlay adds a second checkbox");
    assert!(boxes.iter().all(|element| element.focusable));
    assert!(boxes.iter().all(|element| element.key.as_deref().is_some_and(|key| key.starts_with("task-control-"))));
    assert!(boxes.iter().any(|element| element.label.as_deref() == Some("nested child")));
}

#[test]
fn the_block_wire_sees_every_blocks_key_line_and_drawn_text() {
    use std::cell::RefCell;

    use crate::{BlockRef, BlockWire, RenderWires};

    struct Wired {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        wire: BlockWire,
    }

    let doc = lmdv_md::parse("First paragraph.\n\n- one budget\n- two budget\n\n```rust\nfn main() {}\n```\n");
    let seen: Rc<RefCell<Vec<BlockRef>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let wire: BlockWire = Rc::new(move |element, block: &BlockRef| {
        sink.borrow_mut().push(block.clone());
        element
    });
    let scene = Wired { doc, theme: DocTheme::neutral(false), style: MarkdownStyle::neutral(false), wire };
    let mut runtime = rune::Runtime::new(
        scene,
        |scene: &Wired, _: &mut Cx<Wired>| {
            let mut opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages);
            opts.wires = RenderWires { block: Some(scene.wire.clone()), ..RenderWires::default() };
            render(&scene.doc, &scene.theme, &opts)
        },
        (760.0, 4000.0),
        rune::Env::new(true, 1.0),
    );
    runtime.frame(0.0);

    let seen = seen.borrow();
    assert_eq!(seen.len(), runtime.state.doc.blocks.len(), "one ref per top-level block");
    let first = &seen[0];
    assert_eq!(first.key, "b0");
    assert_eq!((first.line, first.end_line), (0, 1));
    assert_eq!(first.text.trim_end(), "First paragraph.");
    assert_eq!(first.texts.len(), 1);
    assert_eq!(first.texts[0].key.as_deref(), Some("b0-text-0"), "a keyless identity, unique in the window");
    assert_eq!(first.texts[0].index, 0);
    assert_eq!(&first.text[first.texts[0].range.clone()], "First paragraph.");

    // A list: one drawn text per item, each carrying the item key the app can
    // match against `SelectedText::path()`.
    let list = &seen[1];
    assert_eq!(list.key, "b1");
    assert_eq!((list.line, list.end_line), (2, 5));
    let items: Vec<String> = list.texts.iter().filter_map(|text| text.path.first().cloned()).collect();
    assert_eq!(items, ["i0", "i1"]);
    let second = &list.texts[1];
    assert_eq!(&list.text[second.range.clone()], "two budget");

    // A fence: `code` marks the source as written, and its body is the text.
    let code = &seen[2];
    assert!(code.code && code.key == "b2");
    assert_eq!((code.line, code.end_line), (5, 8));
    assert!(code.text.trim_end().ends_with("fn main() {}"), "{:?}", code.text);
}

#[test]
fn two_identical_keyless_texts_keep_distinct_stable_identities() {
    use std::cell::RefCell;

    use crate::{BlockRef, BlockWire, RenderWires};

    struct Wired {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        wire: BlockWire,
    }

    fn render_once(doc: &MdDoc) -> Vec<BlockRef> {
        let seen: Rc<RefCell<Vec<BlockRef>>> = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        let wire: BlockWire = Rc::new(move |element, block: &BlockRef| {
            sink.borrow_mut().push(block.clone());
            element
        });
        let scene =
            Wired { doc: doc.clone(), theme: DocTheme::neutral(false), style: MarkdownStyle::neutral(false), wire };
        let mut runtime = rune::Runtime::new(
            scene,
            |scene: &Wired, _: &mut Cx<Wired>| {
                let mut opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages);
                opts.wires = RenderWires { block: Some(scene.wire.clone()), ..RenderWires::default() };
                render(&scene.doc, &scene.theme, &opts)
            },
            (760.0, 900.0),
            rune::Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        seen.borrow().clone()
    }

    // List items are drawn without a text key; two with the same words must
    // still map to different elements, and to the same elements on a rebuild.
    let doc = lmdv_md::parse("- same\n- same\n");
    let first = render_once(&doc);
    let keys: Vec<(String, usize)> =
        first[0].texts.iter().map(|text| (text.key.clone().unwrap_or_default(), text.index)).collect();
    assert_eq!(keys, [("b0-text-0".to_owned(), 0), ("b0-text-1".to_owned(), 1)]);
    assert_eq!(first[0].texts.iter().filter(|text| &first[0].text[text.range.clone()] == "same").count(), 2);

    let second = render_once(&doc);
    let again: Vec<(String, usize)> =
        second[0].texts.iter().map(|text| (text.key.clone().unwrap_or_default(), text.index)).collect();
    assert_eq!(again, keys, "the identities are stable across a rebuild");
}

// ---------------------------------------------------------------------------
// Paint-only highlights (OI-043): source ranges mapped through `Inline::source_map`
// to drawn text, painted without touching selection, copy or line breaks.
// ---------------------------------------------------------------------------

#[test]
fn without_highlights_the_tree_is_byte_identical() {
    for source in [FEATURES, MATH] {
        let plain = Scene::new(source).render();
        let empty = Scene::new(source).highlights(Vec::new()).render();
        assert_eq!(plain.snapshot(), empty.snapshot(), "an empty highlight list changes nothing");
        assert!(plain.marks().is_empty() && empty.marks().is_empty());
        assert_eq!(plain.elements.len(), empty.elements.len());
    }
}

#[test]
fn highlights_paint_each_range_in_a_block() {
    let source = "alpha beta gamma delta.\n\nSecond paragraph.\n";
    let gamma = source.find("gamma").unwrap();
    let tree = Scene::new(source)
        .highlights([
            Highlight::new(0..5, HighlightKind::Find),
            Highlight::new(gamma..gamma + "gamma".len(), HighlightKind::Line),
        ])
        .render();
    assert_eq!(tree.mark_labels(), ["alpha", "gamma"]);
    let marks = tree.marks();
    let theme = DocTheme::neutral(false);
    assert!(marks.iter().all(|mark| mark.rect[2] > 0.0 && mark.rect[3] > 0.0), "each paint has a visible box");
    assert_eq!(marks[0].fill, theme.highlight_find);
    assert_eq!(marks[1].fill, theme.highlight_line);
    assert_eq!(marks[0].key.as_deref(), Some("hl-0"));
    assert_eq!(marks[1].key.as_deref(), Some("hl-1"));
}

#[test]
fn a_landing_highlight_paints_a_heading_and_yields_to_a_find_match() {
    let source = "# Alpha\n\nText\n";
    let tree = Scene::new(source).highlights([Highlight::new(0..7, HighlightKind::Landing)]).render();
    assert_eq!(tree.mark_labels(), ["Alpha"], "the heading block maps to its drawn text");
    let mark = tree.marks()[0];
    assert!(mark.rect[2] > 0.0 && mark.rect[3] > 0.0, "the band has a visible box");
    assert_eq!(mark.fill, DocTheme::neutral(false).highlight_landing);

    // A find match over the same text is the stronger paint.
    let tree = Scene::new(source)
        .highlights([Highlight::new(0..7, HighlightKind::Landing), Highlight::new(2..7, HighlightKind::Find)])
        .render();
    assert_eq!(tree.marks()[0].fill, DocTheme::neutral(false).highlight_find);
}

#[test]
fn highlights_never_move_text_or_change_what_copies() {
    let source = "alpha beta gamma delta.\n\nSecond paragraph.\n";
    let plain = Scene::new(source).render();
    let painted =
        Scene::new(source).highlights([Highlight::new(0..source.find("delta").unwrap(), HighlightKind::Find)]).render();
    let texts = |tree: &ElTree| {
        tree.elements
            .iter()
            .filter(|e| e.role != "mark")
            .map(|e| (e.path.clone(), e.text.clone(), e.rect))
            .collect::<Vec<_>>()
    };
    assert_eq!(texts(&plain), texts(&painted), "paint-only: no text or layout moved");
    assert_eq!(plain.snapshot(), painted.snapshot());
}

#[test]
fn a_highlight_crossing_blocks_is_split_per_block() {
    let source = "alpha beta gamma delta.\n\nSecond paragraph.\n";
    let start = source.find("delta").unwrap();
    let end = source.find("paragraph").unwrap() + "paragraph".len();
    let tree = Scene::new(source).highlights([Highlight::new(start..end, HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["delta.", "Second paragraph"]);
}

#[test]
fn a_highlight_inside_a_link_or_a_code_span_paints_only_drawn_text() {
    let source = "Read [the docs](https://example.com/page) and `cargo test` now.\n";
    let docs = source.find("docs").unwrap();
    let tree = Scene::new(source).highlights([Highlight::new(docs..docs + "docs".len(), HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["docs"], "the link's text is drawn; its URL is not");

    // Only the URL: it draws no text, so the link's label stands in for it (OI-127).
    let url = source.find("example.com").unwrap();
    let tree =
        Scene::new(source).highlights([Highlight::new(url..url + "example.com".len(), HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["the docs"], "a highlight over the destination paints the label");

    // A code span including its backticks still paints the code text alone.
    let open = source.find('`').unwrap();
    let close = source[open + 1..].find('`').unwrap() + open + 1;
    let tree = Scene::new(source).highlights([Highlight::new(open..close + 1, HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["cargo test"]);
}

#[test]
fn a_highlight_in_a_table_cell_or_a_list_item_paints_that_text() {
    let table = "| Name | Value |\n| --- | --- |\n| alpha | one |\n";
    let at = table.find("alpha").unwrap();
    let tree = Scene::new(table).highlights([Highlight::new(at..at + "alpha".len(), HighlightKind::Current)]).render();
    assert_eq!(tree.mark_labels(), ["alpha"]);
    assert!(tree.marks()[0].path.contains("c0"), "the mark is in the first column: {}", tree.marks()[0].path);

    let list = "- first item\n- second item\n";
    let at = list.find("second").unwrap();
    let tree =
        Scene::new(list).highlights([Highlight::new(at..at + "second item".len(), HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["second item"]);
}

#[test]
fn a_highlight_over_a_formula_paints_its_drawn_picture() {
    let source = "Before $x+y$ after.\n";
    let open = source.find('$').unwrap();
    let close = source[open + 1..].find('$').unwrap() + open + 1;

    // The whole formula maps to the object's drawn box: patch 0004 paints the
    // picture where the placeholder takes no width (OI-127).
    let formula = Scene::new(source).math().highlights([Highlight::new(open..close + 1, HighlightKind::Find)]).render();
    let marks = formula.marks();
    assert_eq!(marks.len(), 1, "one paint over the formula: {:?}", formula.mark_labels());
    assert!(
        (marks[0].rect[2] - 24.0).abs() < 0.6 && (marks[0].rect[3] - 12.0).abs() < 0.6,
        "the picture's own box, 24 by 12: {:?}",
        marks[0].rect
    );

    // The TeX after the opening delimiter is unmapped by the parser, so the
    // renderer maps it to the same object.
    let tex = Scene::new(source).math().highlights([Highlight::new(open + 1..close, HighlightKind::Find)]).render();
    assert_eq!(tex.marks().len(), 1, "a range over the TeX paints the formula");
    assert!(tex.marks()[0].rect[2] > 1.0, "and paints the picture, not an empty glyph box");

    // The prose before it stops at the object: a formula is never part of a
    // highlight that ends where its placeholder begins.
    let before = Scene::new(source).math().highlights([Highlight::new(0..open, HighlightKind::Find)]).render();
    assert_eq!(before.mark_labels(), ["Before "]);

    // A range that reaches the prose on both sides paints it, spanning the object.
    let end = source.find("after").unwrap() + "after.".len();
    let around = Scene::new(source).math().highlights([Highlight::new(0..end, HighlightKind::Find)]).render();
    let labels = around.mark_labels();
    assert_eq!(labels.len(), 1, "{labels:?}");
    assert!(labels[0].starts_with("Before "), "{:?}", labels[0]);
    assert!(labels[0].ends_with(" after."), "{:?}", labels[0]);
}

#[test]
fn a_highlight_over_an_inline_image_paints_its_drawn_box() {
    let source = "A ![diagram](./pic.png) here.\n";
    let from = source.find("![").unwrap();
    let to = source.find(')').unwrap() + 1;

    // A resolved picture draws where the placeholder takes no width; a range
    // over any of the image's syntax paints the picture's box (OI-127).
    let tree = Scene::new(source).images().highlights([Highlight::new(from..to, HighlightKind::Find)]).render();
    let marks = tree.marks();
    assert_eq!(marks.len(), 1, "one paint over the picture: {:?}", tree.mark_labels());
    assert!(
        (marks[0].rect[2] - 80.0).abs() < 0.6 && (marks[0].rect[3] - 40.0).abs() < 0.6,
        "the picture's own box, 80 by 40: {:?}",
        marks[0].rect
    );

    // Without a resolver the alt text is drawn in the object's place, so the
    // whole image's source bytes paint that fallback text.
    let tree = Scene::new(source).highlights([Highlight::new(from..to, HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["diagram"]);
}

#[test]
fn a_highlight_over_front_matter_paints_the_key_value_or_item() {
    let source = "---\ntitle: A quiet page\ntags:\n  - alpha\n  - beta\n---\n\n# A quiet page\n\nBody.\n";

    // A value in the open card.
    let value = source.find("A quiet page").unwrap();
    let tree =
        Scene::new(source).details(true).highlights([Highlight::new(value..value + 12, HighlightKind::Line)]).render();
    assert!(tree.mark_labels().contains(&"A quiet page"), "the value paints: {:?}", tree.mark_labels());

    // The key paints in the card and in the closed summary; the summary is the
    // only drawn copy while the card is closed.
    let key = source.find("title").unwrap();
    let open =
        Scene::new(source).details(true).highlights([Highlight::new(key..key + 5, HighlightKind::Find)]).render();
    assert_eq!(open.mark_labels().iter().filter(|label| **label == "title").count(), 2, "{:?}", open.mark_labels());
    let closed = Scene::new(source).highlights([Highlight::new(key..key + 5, HighlightKind::Find)]).render();
    assert_eq!(closed.mark_labels(), ["title"], "the collapsed card's summary carries the key");

    // A list item paints its own chip, not the whole list.
    let alpha = source.find("alpha").unwrap();
    let tree =
        Scene::new(source).details(true).highlights([Highlight::new(alpha..alpha + 5, HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["alpha"]);

    // An invalid block draws verbatim; its bytes paint the raw text.
    let raw = "---\n{not flat}\n---\n\nBody.\n";
    let at = raw.find("{not flat}").unwrap();
    let tree = Scene::new(raw).details(true).highlights([Highlight::new(at..at + 10, HighlightKind::Line)]).render();
    assert_eq!(tree.mark_labels(), ["{not flat}"]);
}

#[test]
fn a_highlight_over_a_heading_also_paints_its_generated_toc_label() {
    let source = "# Intro\n\n[TOC]\n\n## Second section\n\nBody.\n";
    let heading = source.find("Second section").unwrap();
    let tree = Scene::new(source).highlights([Highlight::new(heading..heading + 14, HighlightKind::Landing)]).render();
    let labels = tree.mark_labels();
    assert_eq!(labels.iter().filter(|label| **label == "Second section").count(), 2, "heading and TOC: {labels:?}");
    assert!(tree.has_key("toc-1"), "the generated row is keyed");

    // A find hit is counted once and revealed at the heading, so its earlier
    // TOC copy is not painted as well.
    let find = Scene::new(source).highlights([Highlight::new(heading..heading + 14, HighlightKind::Find)]).render();
    assert_eq!(
        find.mark_labels().iter().filter(|label| **label == "Second section").count(),
        1,
        "find paints the heading only: {:?}",
        find.mark_labels()
    );
}

#[test]
fn overlapping_highlights_paint_the_strongest_kind_once() {
    let source = "one two three\n";
    let theme = DocTheme::neutral(false);
    let identical = Scene::new(source)
        .highlights([Highlight::new(0..7, HighlightKind::Find), Highlight::new(0..7, HighlightKind::Current)])
        .render();
    assert_eq!(identical.mark_labels(), ["one two"]);
    assert_eq!(identical.marks().len(), 1, "the current kind paints once");
    assert_eq!(identical.marks()[0].fill, theme.highlight_current);

    // A partial overlap splits at the boundaries: find before, current inside.
    let partial = Scene::new(source)
        .highlights([Highlight::new(0..7, HighlightKind::Find), Highlight::new(4..7, HighlightKind::Current)])
        .render();
    assert_eq!(partial.mark_labels(), ["one ", "two"]);
    let marks = partial.marks();
    assert_eq!(marks[0].fill, theme.highlight_find);
    assert_eq!(marks[1].fill, theme.highlight_current);

    // Two touching matches stay two paints, so each keeps its own scroll key.
    let adjacent = Scene::new("abc def\n")
        .highlights([Highlight::new(0..3, HighlightKind::Find), Highlight::new(3..7, HighlightKind::Find)])
        .render();
    let keys: Vec<_> = adjacent.marks().iter().filter_map(|mark| mark.key.clone()).collect();
    assert_eq!(keys, ["hl-0", "hl-1"]);
    assert_eq!(adjacent.mark_labels(), ["abc", " def"]);
}

#[test]
fn empty_and_out_of_range_highlights_are_ignored() {
    let source = "alpha beta.\n";
    let tree = Scene::new(source)
        .highlights([
            Highlight::new(3..3, HighlightKind::Find),
            Highlight::new(source.len() + 10..source.len() + 20, HighlightKind::Current),
            Highlight::new(usize::MAX - 2..usize::MAX, HighlightKind::Line),
        ])
        .render();
    assert!(tree.marks().is_empty());
    assert_eq!(tree.snapshot(), Scene::new(source).render().snapshot());
}

#[test]
fn a_highlight_paints_inside_fenced_and_indented_code() {
    let fenced = "before\n\n```rust\nfn main() {\n    let x = 1;\n}\n```\n";
    let at = fenced.find("let x = 1;").unwrap();
    let tree =
        Scene::new(fenced).highlights([Highlight::new(at..at + "let x = 1;".len(), HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["let x = 1;"]);

    let indented = "    plain\n    code\n";
    let at = indented.find("code").unwrap();
    let tree = Scene::new(indented).highlights([Highlight::new(at..at + "code".len(), HighlightKind::Line)]).render();
    assert_eq!(tree.mark_labels(), ["code"]);

    // Four spaces make an indented block even when its first line starts with
    // backticks, so it must not be mistaken for a fence.
    let fence_like = "    ```\n    text\n";
    let at = fence_like.find("text").unwrap();
    let tree = Scene::new(fence_like).highlights([Highlight::new(at..at + "text".len(), HighlightKind::Find)]).render();
    assert_eq!(tree.mark_labels(), ["text"]);
}

#[test]
fn a_changed_highlight_repaints_through_the_block_memo() {
    use std::cell::RefCell;

    struct Live {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        highlights: Rc<RefCell<Vec<Highlight>>>,
    }

    let source = "alpha beta.\n\nsecond paragraph.\n";
    let highlights = Rc::new(RefCell::new(vec![Highlight::new(0..5, HighlightKind::Find)]));
    let live = Live {
        doc: lmdv_md::parse(source),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
        highlights: highlights.clone(),
    };
    let mut runtime = rune::Runtime::new(
        live,
        |live: &Live, _: &mut Cx<Live>| {
            let opts =
                RenderOptions::new(760.0, &live.style, &NoMath, &NoImages).highlights(live.highlights.borrow().clone());
            render(&live.doc, &live.theme, &opts)
        },
        (760.0, 1200.0),
        rune::Env::new(true, 1.0),
    );
    let marks =
        |runtime: &rune::Runtime<Live>| runtime.elements().into_iter().filter(|e| e.role == "mark").collect::<Vec<_>>();
    runtime.frame(0.0);
    assert_eq!(marks(&runtime).len(), 1);
    assert_eq!(marks(&runtime)[0].label.as_deref(), Some("alpha"));
    assert!(runtime.find(&crate::highlight_key(0)).is_some(), "the current match is a scroll target");

    // A new match in the second block: the memo version sees it and repaints,
    // while the first block's memo stays reusable.
    let second = source.find("second").unwrap();
    *highlights.borrow_mut() = vec![Highlight::new(second..second + "second".len(), HighlightKind::Current)];
    runtime.invalidate();
    runtime.frame(0.0);
    let painted = marks(&runtime);
    assert_eq!(painted.len(), 1);
    assert_eq!(painted[0].label.as_deref(), Some("second"));
    assert_eq!(painted[0].fill, runtime.state.theme.highlight_current);

    // The same highlights a frame later reuse the memo and paint once.
    runtime.invalidate();
    runtime.frame(0.0);
    let again = marks(&runtime);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].label.as_deref(), Some("second"));
}

// ---------------------------------------------------------------------------
// Table wire (M-06, X-16): every drawn table hands the app its key, source
// range, alignment and drawn cells; without a wire the tree is unchanged.
// ---------------------------------------------------------------------------

#[test]
fn table_cells_keep_their_links_and_drawn_text() {
    let source = "| Name | Site |\n| :--- | ---: |\n| Docs | [site](https://example.com/x) |\n";
    let doc = lmdv_md::parse(source);
    let table = crate::table_refs(&doc).into_iter().next().expect("one table");
    assert_eq!(table.head[0].text, "Name");
    assert_eq!(table.head[1].text, "Site");
    let cell = &table.rows[0][1];
    assert_eq!(cell.text, "site", "the link's label is the cell's drawn text");
    assert_eq!(cell.links.len(), 1);
    assert_eq!(&cell.text[cell.links[0].range.clone()], "site");
    assert_eq!(cell.links[0].dest, "https://example.com/x");
    assert!(table.rows[0][0].links.is_empty() && table.rows[0][0].task.is_none());
}

#[test]
fn table_cells_collapse_whitespace_and_keep_their_link_offsets() {
    let source = "| A |\n| - |\n|  [the   docs](page.md)  |\n";
    let doc = lmdv_md::parse(source);
    let table = crate::table_refs(&doc).into_iter().next().expect("one table");
    let cell = &table.rows[0][0];
    assert_eq!(cell.text, "the docs", "runs of whitespace collapse");
    assert_eq!(&cell.text[cell.links[0].range.clone()], "the docs");
    assert_eq!(cell.links[0].dest, "page.md");
}

#[test]
fn a_table_keeps_its_formula_text_in_a_cell() {
    let source = "| A |\n| - |\n| $x^2$ |\n";
    let doc = lmdv_md::parse(source);
    let table = crate::table_refs(&doc).into_iter().next().expect("one table");
    assert_eq!(table.rows[0][0].text, "x^2");
    assert!(table.rows[0][0].links.is_empty());
}

#[test]
fn a_table_cell_shows_a_task_glyph_and_keeps_its_state() {
    use lmdv_md::{Inline, InlineObject, InlineObjectKind, Table};

    let mut cell = Inline { text: format!("{} item", lmdv_md::OBJECT_CHAR), ..Inline::default() };
    cell.objects.push(InlineObject { range: 0..3, kind: InlineObjectKind::TaskCheckbox { checked: true }, html: None });
    let table = Table { head: vec![cell], rows: Vec::new(), ..Table::default() };
    let drawn = crate::table::table_ref_for("b0", 0, &table);
    assert_eq!(drawn.head[0].text, "☑ item", "the preview shows the disabled box as a glyph");
    assert_eq!(drawn.head[0].task, Some(true), "and knows its state, so it stays inert");
}

#[test]
fn the_table_wire_sees_every_table_and_changes_no_tree() {
    use std::cell::RefCell;

    use crate::{RenderWires, TableRef, TableWire};

    struct Wired {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        wire: Option<TableWire>,
    }

    let source = "| Name | Qty | Notes |\n| :--- | ---: | --- |\n| Alpha | 2 | $x^2$ |\n| Beta | 10 | **bold** text |\n\n> | In | Quote |\n> | - | - |\n> | one | two |\n";
    let seen: Rc<RefCell<Vec<TableRef>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let wire: TableWire = Rc::new(move |element, table: &TableRef| {
        sink.borrow_mut().push(table.clone());
        element
    });
    let make = |wire: Option<TableWire>| Wired {
        doc: lmdv_md::parse(source),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
        wire,
    };
    let runtime = |scene: Wired| {
        let mut runtime = rune::Runtime::new(
            scene,
            |scene: &Wired, _: &mut Cx<Wired>| {
                let mut opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages);
                if let Some(wire) = &scene.wire {
                    opts.wires = RenderWires { table: Some(wire.clone()), ..RenderWires::default() };
                }
                render(&scene.doc, &scene.theme, &opts)
            },
            (760.0, 1200.0),
            rune::Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        runtime
    };

    let plain = runtime(make(None));
    let wired = runtime(make(Some(wire)));
    let elements = |runtime: &rune::Runtime<Wired>| runtime.elements();
    assert_eq!(
        ElTree { elements: elements(&plain) }.snapshot(),
        ElTree { elements: elements(&wired) }.snapshot(),
        "a table wire that returns its element leaves the tree byte-identical"
    );

    let seen = seen.borrow();
    assert_eq!(seen.len(), 2, "one ref per drawn table, nested ones included");
    let top = &seen[0];
    assert_eq!(top.block, "b0");
    assert_eq!(top.index, 0);
    assert_eq!(top.columns, 3);
    assert_eq!(top.align, [lmdv_md::Align::Left, lmdv_md::Align::Right, lmdv_md::Align::None]);
    fn cell_texts(cells: &[crate::TableCell]) -> Vec<&str> {
        cells.iter().map(|cell| cell.text.as_str()).collect()
    }
    assert_eq!(cell_texts(&top.head), ["Name", "Qty", "Notes"]);
    assert_eq!(top.rows.len(), 2);
    assert_eq!(cell_texts(&top.rows[0]), ["Alpha", "2", "x^2"], "a formula keeps its TeX");
    assert_eq!(cell_texts(&top.rows[1]), ["Beta", "10", "bold text"], "markup disappears");
    assert_eq!(
        &source[top.source.clone()],
        source[..source.find("\n\n>").unwrap()].to_owned() + "\n",
        "the table's own source range, trailing newline included"
    );
    assert_eq!((top.line, top.end_line), (0, 4));

    assert_eq!(crate::table_refs(&plain.state.doc), *seen, "the public helper reports the same tables as the wire");

    let quoted = &seen[1];
    assert_eq!(quoted.block, "b1", "the nested table names its top-level block");
    assert_eq!(quoted.index, 1);
    assert_eq!(cell_texts(&quoted.head), ["In", "Quote"]);
    assert_eq!(cell_texts(&quoted.rows[0]), ["one", "two"]);
    assert_eq!(quoted.rows.len(), 1);
    assert!(quoted.source.start > top.source.end, "each table keeps its own source range");

    // A wire that adds chrome changes only the wired tree.
    let marker: TableWire = Rc::new(|element, _| rune::col().key("table-bar").child(element));
    let marked = runtime(make(Some(marker)));
    let tree = ElTree { elements: elements(&marked) };
    assert!(tree.has_key("table-bar"));
    assert!(!ElTree { elements: elements(&plain) }.has_key("table-bar"));
}

// ---------------------------------------------------------------------------
// Media wire (V-01–V-10): every drawn image/diagram hands the app its block,
// source, alt and natural size; without a wire the tree is unchanged.
// ---------------------------------------------------------------------------

#[test]
fn the_media_wire_sees_images_and_diagrams_and_changes_no_tree() {
    use std::cell::RefCell;

    use crate::{MediaKind, MediaRef, MediaWire, RenderWires};

    struct Wired {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        images: WiredImages,
        wire: Option<MediaWire>,
    }

    #[derive(Clone)]
    struct WiredImages(std::sync::Arc<rune::Image>);

    impl crate::ImageResolver for WiredImages {
        fn resolve(&self, _src: &str, _alt: &str, _title: &str) -> Option<rune::Image> {
            Some((*self.0).clone())
        }
    }

    let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
    let picture = cache.rgba(4, 2, vec![0x80; 4 * 2 * 4]);
    picture.wait().expect("the fixture decodes");
    let source = "![Alt text](./picture.png)\n\n```mermaid\nflowchart LR\n    A --> B\n```\n";
    let seen: Rc<RefCell<Vec<MediaRef>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let wire: MediaWire = Rc::new(move |element, media: &MediaRef| {
        sink.borrow_mut().push(media.clone());
        element
    });
    let make = |wire: Option<MediaWire>| Wired {
        doc: lmdv_md::parse(source),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
        images: WiredImages(std::sync::Arc::new(picture.clone())),
        wire,
    };
    let runtime = |scene: Wired| {
        let mut runtime = rune::Runtime::new(
            scene,
            |scene: &Wired, _: &mut Cx<Wired>| {
                let mut opts = RenderOptions::new(760.0, &scene.style, &NoMath, &scene.images);
                if let Some(wire) = &scene.wire {
                    opts.wires = RenderWires { media: Some(wire.clone()), ..RenderWires::default() };
                }
                render(&scene.doc, &scene.theme, &opts)
            },
            (760.0, 1200.0),
            rune::Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        runtime
    };

    let plain = runtime(make(None));
    let wired = runtime(make(Some(wire)));
    let elements = |runtime: &rune::Runtime<Wired>| runtime.elements();
    assert_eq!(
        ElTree { elements: elements(&plain) }.snapshot(),
        ElTree { elements: elements(&wired) }.snapshot(),
        "a media wire that returns its element leaves the tree byte-identical"
    );

    let seen = seen.borrow();
    assert_eq!(seen.len(), 2, "one ref per drawn image and diagram");
    let image = &seen[0];
    assert_eq!(image.kind, MediaKind::Image);
    assert_eq!(image.block, "b0");
    assert_eq!(image.index, 0);
    assert_eq!(image.source, "./picture.png");
    assert_eq!(image.alt, "Alt text");
    assert_eq!((image.width, image.height), (4.0, 2.0), "natural pixels, not the drawn size");
    assert_eq!((image.line, image.end_line), (0, 1));

    let diagram = &seen[1];
    assert_eq!(diagram.kind, MediaKind::Diagram);
    assert_eq!(diagram.block, "b1");
    assert_eq!(diagram.index, 1);
    assert!(diagram.source.contains("flowchart LR"), "the diagram carries its Mermaid source");
    assert_eq!(diagram.alt, "");
    // OI-140: the app re-measures at the window width when the preview opens,
    // so the renderer does not lay the diagram out a second time.
    assert_eq!((diagram.width, diagram.height), (0.0, 0.0), "no second layout: {diagram:?}");
    assert_eq!((diagram.line, diagram.end_line), (2, 6));

    let marker: MediaWire = Rc::new(|element, _| rune::col().key("media-chrome").child(element));
    let marked = runtime(make(Some(marker)));
    let tree = ElTree { elements: elements(&marked) };
    assert!(tree.has_key("media-chrome"));
    assert!(!ElTree { elements: elements(&plain) }.has_key("media-chrome"));
}

#[test]
fn missing_images_and_unsupported_diagrams_never_reach_the_media_wire() {
    use std::cell::RefCell;

    use crate::{MediaRef, MediaWire};

    struct Sink {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        wire: MediaWire,
    }

    let source = "![Missing](./gone.png)\n\n```mermaid\nnot a diagram {{{\n```\n";
    let seen: Rc<RefCell<Vec<MediaRef>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let wire: MediaWire = Rc::new(move |element, media: &MediaRef| {
        sink.borrow_mut().push(media.clone());
        element
    });
    let scene = Sink {
        doc: lmdv_md::parse(source),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
        wire,
    };
    let mut runtime = rune::Runtime::new(
        scene,
        |scene: &Sink, _: &mut Cx<Sink>| {
            let opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages).media_wire(scene.wire.clone());
            render(&scene.doc, &scene.theme, &opts)
        },
        (760.0, 900.0),
        rune::Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    assert!(seen.borrow().is_empty(), "a broken image and an unsupported diagram are inert");
}

// ---- L-12: image maps and SVG links --------------------------------------

/// A runtime whose article uses the square image resolver and an area wire
/// that records every `<area>` it wraps.
fn image_map_tree(source: &str) -> (ElTree, Rc<std::cell::RefCell<Vec<crate::AreaRef>>>) {
    use std::cell::RefCell;

    use crate::{AreaRef, AreaWire};

    struct Map {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        seen: Rc<RefCell<Vec<AreaRef>>>,
    }

    let seen: Rc<RefCell<Vec<AreaRef>>> = Rc::new(RefCell::new(Vec::new()));
    let scene = Map {
        doc: lmdv_md::parse(source),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
        seen,
    };
    let mut runtime = rune::Runtime::new(
        scene,
        |scene: &Map, _: &mut Cx<Map>| {
            let sink = scene.seen.clone();
            let wire: AreaWire = Rc::new(move |element, area: &AreaRef| {
                sink.borrow_mut().push(area.clone());
                element
            });
            let opts = RenderOptions::new(760.0, &scene.style, &NoMath, &SQUARE_IMAGES).area_wire(wire);
            render(&scene.doc, &scene.theme, &opts)
        },
        (760.0, 900.0),
        rune::Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    let seen = runtime.state.seen.clone();
    (ElTree { elements: runtime.elements() }, seen)
}

#[test]
fn an_image_map_draws_scaled_area_boxes_and_reports_their_geometry() {
    let source = "<div><img src=\"shot.png\" alt=\"Map\" usemap=\"#m\"><map name=\"m\">\
                  <area href=\"#one\" alt=\"One\" shape=\"rect\" coords=\"0,0,4,4\">\
                  <area href=\"#two\" alt=\"Two\" shape=\"rect\" coords=\"4,0,8,4\">\
                  <area href=\"#c\" alt=\"Circle\" shape=\"circle\" coords=\"2,2,1\">\
                  <area href=\"#all\" alt=\"All\" shape=\"default\">\
                  </map></div>\n";
    let (tree, seen) = image_map_tree(source);
    let wrapper = tree.by_key("image-map").expect("the mapped picture").rect;
    assert_eq!((wrapper[2], wrapper[3]), (8.0, 4.0), "the 8×4 picture box");

    let area = |key: &str| tree.by_key(key).unwrap_or_else(|| panic!("{key}")).rect;
    let first = area("area-0");
    assert_eq!([first[0] - wrapper[0], first[1] - wrapper[1], first[2], first[3]], [0.0, 0.0, 4.0, 4.0]);
    let second = area("area-1");
    assert_eq!([second[0] - wrapper[0], second[2], second[3]], [4.0, 4.0, 4.0]);
    let circle = area("area-2");
    assert_eq!(
        [circle[0] - wrapper[0], circle[1] - wrapper[1], circle[2], circle[3]],
        [1.0, 1.0, 2.0, 2.0],
        "a circle gets the box around its points"
    );
    let all = area("area-3");
    assert_eq!([all[0] - wrapper[0], all[1] - wrapper[1], all[2], all[3]], [0.0, 0.0, 8.0, 4.0]);

    let seen = seen.borrow();
    assert_eq!(seen.len(), 4, "every area reached the wire");
    assert_eq!(seen[0].block, "b0");
    assert_eq!(seen[0].map, "m");
    assert_eq!(seen[0].dest, "#one");
    assert_eq!(seen[0].alt, "One");
    assert_eq!(seen[0].shape, crate::AreaShape::Rect);
    assert_eq!(seen[0].coords, vec![0.0, 0.0, 4.0, 4.0]);
    assert_eq!(seen[2].shape, crate::AreaShape::Circle);
    assert_eq!(seen[3].shape, crate::AreaShape::Default);
}

#[test]
fn an_image_map_without_an_area_wire_is_the_plain_picture() {
    let source = "<div><img src=\"shot.png\" alt=\"Map\" usemap=\"#m\">\
                  <map name=\"m\"><area href=\"#one\" alt=\"One\" coords=\"0,0,4,4\"></map></div>\n";
    let scene = Scene::new(source).images();
    let tree = scene.render();
    assert!(!tree.has_key("image-map"), "no hit boxes without the app's wire");
    assert!(!tree.has_key("area-0"));
    assert!(tree.has_key("image"), "the picture still draws");
}

#[test]
fn an_svg_draws_its_link_text_and_each_anchor_opens_its_own_href() {
    use std::cell::RefCell;

    use crate::{LinkWire, RenderOptions};

    struct Svg {
        doc: MdDoc,
        theme: DocTheme,
        style: MarkdownStyle,
        clicked: Rc<RefCell<Vec<String>>>,
    }

    let source = "<div><svg><a href=\"#a\">Alpha</a> <a xlink:href=\"#b\">Beta</a></svg></div>\n";
    let scene = Svg {
        doc: lmdv_md::parse(source),
        theme: DocTheme::neutral(false),
        style: MarkdownStyle::neutral(false),
        clicked: Rc::new(RefCell::new(Vec::new())),
    };
    let mut runtime = rune::Runtime::new(
        scene,
        |scene: &Svg, _: &mut Cx<Svg>| {
            let wire: LinkWire = Rc::new(|element| {
                element.on_link(|scene: &mut Svg, url: &str, _| scene.clicked.borrow_mut().push(url.to_owned()))
            });
            let opts = RenderOptions::new(760.0, &scene.style, &NoMath, &NoImages).link_wire(wire);
            render(&scene.doc, &scene.theme, &opts)
        },
        (760.0, 900.0),
        rune::Env::new(true, 1.0),
    );
    runtime.frame(0.0);
    let elements = runtime.elements();
    let group = elements
        .iter()
        .find(|element| element.role == "group" && element.label.as_deref() == Some("SVG"))
        .expect("the SVG group");
    assert!(group.rect[3] >= 0.0);
    let alpha =
        elements.iter().find(|element| element.text.as_deref() == Some("Alpha")).expect("the first anchor's text");
    let [x, y, w, h] = alpha.rect;

    // A click inside “Alpha” follows its own `href` (`xlink:href` became
    // `href` in the parser), never the second anchor's.
    runtime.pointer_move(x + w * 0.5, y + h * 0.5);
    runtime.pointer_down(x + w * 0.5, y + h * 0.5);
    runtime.pointer_up(x + w * 0.5, y + h * 0.5);
    runtime.frame(0.0);
    assert_eq!(runtime.state.clicked.borrow().as_slice(), ["#a"]);
    assert!(elements.iter().any(|element| element.text.as_deref() == Some("Beta")), "the second anchor draws too");
}

// ------------------------------------------------ SVG geometry and HTML cards

fn find_html_tag<'a>(node: &'a lmdv_md::HtmlNode, name: &str) -> Option<&'a lmdv_md::HtmlNode> {
    if node.tag.name() == name {
        return Some(node);
    }
    node.children.iter().find_map(|child| match child {
        lmdv_md::HtmlChild::Node(child) => find_html_tag(child, name),
        lmdv_md::HtmlChild::Text(_) => None,
    })
}

fn shape_from_svg(source: &str, text: rune::Color) -> rune::shape::Shape {
    let doc = lmdv_md::parse(source);
    let fragment = match &doc.blocks[0] {
        lmdv_md::Block::HtmlBlock(node) => node,
        other => panic!("html block: {other:?}"),
    };
    let svg = find_html_tag(fragment, "svg").expect("svg node");
    crate::html::svg_shape(svg, text)
}

fn close_to(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn svg_shapes_build_fills_strokes_and_group_transforms() {
    let doc = lmdv_md::parse(concat!(
        "<div><svg viewBox=\"0 0 100 50\">",
        "<rect x=\"1\" y=\"2\" width=\"10\" height=\"20\" fill=\"#ff0000\"/>",
        "<g transform=\"translate(5,7)\"><circle cx=\"3\" cy=\"4\" r=\"2\" fill=\"blue\" stroke=\"black\" stroke-width=\"2\"/></g>",
        "<path d=\"M0 0 L4 4\" fill=\"none\" stroke=\"green\"/>",
        "</svg></div>\n",
    ));
    let fragment = match &doc.blocks[0] {
        lmdv_md::Block::HtmlBlock(node) => node,
        other => panic!("html block: {other:?}"),
    };
    let svg = find_html_tag(fragment, "svg").expect("the svg node");
    let shape = crate::html::svg_shape(svg, rune::Color::BLACK);
    assert!(!shape.is_empty(), "geometry reaches the shape");
    assert_eq!(shape.view_box, Some([100.0, 50.0]));
    match &shape.ops[0] {
        rune::shape::Op::Rect { rect, .. } => assert_eq!(*rect, [1.0, 2.0, 10.0, 20.0]),
        other => panic!("the rect is a box primitive: {other:?}"),
    }
    let transformed = shape.ops.iter().find_map(|op| match op {
        rune::shape::Op::Fill { points, .. } if points.len() > 8 => Some(points.clone()),
        _ => None,
    });
    let circle = transformed.expect("the translated circle is a filled polygon");
    assert!(circle.iter().all(|[x, y]| *x >= 5.0 && *y >= 7.0), "the group transform moved it: {circle:?}");
    assert!(shape.ops.iter().any(|op| matches!(op, rune::shape::Op::Stroke { .. })), "strokes survive");
}

#[test]
fn svg_dasharray_paints_styled_strokes_and_keeps_caps_transforms_and_opacity() {
    let doc = lmdv_md::parse(concat!(
        "<div><svg viewBox=\"0 0 100 50\">",
        "<rect x=\"1\" y=\"2\" width=\"10\" height=\"20\" fill=\"none\" stroke=\"#ff0000\" stroke-width=\"2\" ",
        "stroke-dasharray=\"4 2\" stroke-linecap=\"square\"/>",
        "<line x1=\"0\" y1=\"0\" x2=\"10\" y2=\"0\" stroke=\"blue\" stroke-dasharray=\"5,5,1\" stroke-linecap=\"butt\"/>",
        "<path d=\"M0 0 L10 10 L20 0\" fill=\"none\" stroke=\"green\" stroke-dasharray=\"3\"/>",
        "<circle cx=\"5\" cy=\"5\" r=\"3\" stroke=\"black\" stroke-dasharray=\"none\"/>",
        "<polyline points=\"0,0 5,5 10,0\" fill=\"none\" stroke=\"black\" stroke-dasharray=\"4,2,1,0\"/>",
        "<polygon points=\"0,0 5,5 10,0\" fill=\"red\" stroke=\"black\" stroke-dasharray=\"2 0\"/>",
        "<g transform=\"translate(30,5)\"><circle cx=\"2\" cy=\"2\" r=\"2\" fill=\"none\" ",
        "stroke=\"#ff0000\" stroke-dasharray=\"2 1\" stroke-linecap=\"round\" opacity=\"0.5\"/></g>",
        "</svg></div>\n",
    ));
    let fragment = match &doc.blocks[0] {
        lmdv_md::Block::HtmlBlock(node) => node,
        other => panic!("html block: {other:?}"),
    };
    let svg = find_html_tag(fragment, "svg").expect("the svg node");
    let shape = crate::html::svg_shape(svg, rune::Color::BLACK);
    let styled: Vec<&rune::shape::StyledStrokeOp> = shape
        .ops
        .iter()
        .filter_map(|op| match op {
            rune::shape::Op::StrokeStyled(styled) => Some(styled.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(styled.len(), 5, "rect, line, path, polyline and the translated circle: {:?}", shape.ops);

    // Rect: square cap, 4 on 2 off, closed.
    assert_eq!(styled[0].style.dash_array(), &[4.0, 2.0]);
    assert_eq!(styled[0].style.cap(), rune::shape::LineCap::Square);
    assert!(styled[0].closed);
    assert_eq!(styled[0].width, 2.0);

    // Line: odd lists repeat once; butt cap.
    assert_eq!(styled[1].style.dash_array(), &[5.0, 5.0, 1.0, 5.0, 5.0, 1.0]);
    assert_eq!(styled[1].style.cap(), rune::shape::LineCap::Butt);

    // Path: a single value repeats, default round cap.
    assert_eq!(styled[2].style.dash_array(), &[3.0, 3.0]);
    assert_eq!(styled[2].style.cap(), rune::shape::LineCap::Round);

    // Polyline: zero gap is valid and stays in the pattern.
    assert_eq!(styled[3].style.dash_array(), &[4.0, 2.0, 1.0, 0.0]);
    assert!(!styled[3].closed);

    // Group transform + opacity: translated geometry and half-alpha paint.
    let circle = &styled[4];
    assert_eq!(circle.style.dash_array(), &[2.0, 1.0]);
    assert_eq!(circle.style.cap(), rune::shape::LineCap::Round);
    assert!(circle.points.iter().all(|[x, y]| *x >= 30.0 && *x <= 34.0 && *y >= 5.0 && *y <= 9.0));
    assert!((circle.color.a - 0.5).abs() < 0.001, "opacity multiplies stroke alpha: {:?}", circle.color);
    assert!((circle.color.r - 1.0).abs() < 0.001, "the stroke keeps its colour");

    // `none` and an all-zero-gap list fall back to ordinary solid strokes.
    let solid = shape.ops.iter().filter(|op| matches!(op, rune::shape::Op::Stroke { .. })).count();
    assert_eq!(solid, 2, "circle `none` and polygon `2 0` are solid: {:?}", shape.ops);
    assert!(shape.ops.iter().any(|op| matches!(op, rune::shape::Op::Fill { .. })), "the polygon fill survives");
}

#[test]
fn svg_dasharray_invalid_values_fall_back_to_solid() {
    for value in ["none", "", "10 -2", "2px bad", "0 0", "2 0", "NaN"] {
        let source = format!(
            "<div><svg viewBox=\"0 0 10 10\"><line x1=\"0\" y1=\"0\" x2=\"10\" y2=\"0\" stroke=\"black\" stroke-dasharray=\"{value}\"/></svg></div>\n"
        );
        let doc = lmdv_md::parse(&source);
        let fragment = match &doc.blocks[0] {
            lmdv_md::Block::HtmlBlock(node) => node,
            other => panic!("html block: {other:?}"),
        };
        let svg = find_html_tag(fragment, "svg").expect("svg");
        let shape = crate::html::svg_shape(svg, rune::Color::BLACK);
        assert!(
            shape.ops.iter().all(|op| !matches!(op, rune::shape::Op::StrokeStyled(_))),
            "invalid {value:?} must stay solid: {:?}",
            shape.ops
        );
        assert!(
            shape.ops.iter().any(|op| matches!(op, rune::shape::Op::Stroke { .. })),
            "the line still draws for {value:?}"
        );
    }
}

#[test]
fn svg_defs_gradients_resolve_linear_radial_inheritance_and_fallback() {
    let text = rune::Color { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
    let doc = lmdv_md::parse(concat!(
        "<div><svg viewBox=\"0 0 100 100\">",
        "<defs>",
        "<linearGradient id=\"base\"><stop offset=\"0%\" stop-color=\"#ff0000\"/>",
        "<stop offset=\"100%\" stop-color=\"#0000ff\" stop-opacity=\"0.5\"/></linearGradient>",
        "<linearGradient id=\"lg\" href=\"#base\" x1=\"0\" y1=\"0\" x2=\"100\" y2=\"0\" ",
        "gradientUnits=\"userSpaceOnUse\" gradientTransform=\"translate(5 0)\"/>",
        "<radialGradient id=\"rg\" cx=\"50%\" cy=\"50%\" r=\"50%\">",
        "<stop offset=\"0\" stop-color=\"white\"/><stop offset=\"1\" stop-color=\"black\"/></radialGradient>",
        "<linearGradient id=\"empty\"/>",
        "</defs>",
        "<rect x=\"0\" y=\"0\" width=\"100\" height=\"100\" fill=\"url(#lg)\" stroke=\"url(#rg)\" stroke-width=\"2\"/>",
        "<circle cx=\"50\" cy=\"50\" r=\"20\" fill=\"url(#rg)\" stroke=\"url(#missing) currentColor\" stroke-width=\"3\"/>",
        "<rect x=\"0\" y=\"0\" width=\"5\" height=\"5\" fill=\"url(#empty)\"/>",
        "<rect x=\"0\" y=\"0\" width=\"5\" height=\"5\" fill=\"url(#missing)\"/>",
        "</svg></div>\n",
    ));
    let fragment = match &doc.blocks[0] {
        lmdv_md::Block::HtmlBlock(node) => node,
        other => panic!("html block: {other:?}"),
    };
    let svg = find_html_tag(fragment, "svg").expect("the svg node");
    let shape = crate::html::svg_shape(svg, text);

    let linear = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::RectGradient { rect, gradient, .. } if *rect == [0.0, 0.0, 100.0, 100.0] => {
                Some(gradient.as_ref())
            }
            _ => None,
        })
        .expect("the linear-gradient rect fill");
    assert_eq!(linear.kind(), rune::shape::GradientKind::Linear { start: [5.0, 0.0], end: [105.0, 0.0] });
    assert_eq!(linear.stops().len(), 2, "stops inherit through href");
    assert!((linear.stops()[1].1.a - 0.5).abs() < 0.001, "stop-opacity survives: {:?}", linear.stops());

    let radial = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::FillGradient { gradient, .. } => Some(gradient.as_ref()),
            _ => None,
        })
        .expect("the radial-gradient circle fill");
    match radial.kind() {
        rune::shape::GradientKind::Radial { center, radius, rotation } => {
            assert!((center[0] - 50.0).abs() < 0.001 && (center[1] - 50.0).abs() < 0.001);
            assert!((radius[0] - 20.0).abs() < 0.001 && (radius[1] - 20.0).abs() < 0.001);
            assert!(rotation.abs() < 0.001);
        }
        other => panic!("expected a radial gradient: {other:?}"),
    }
    assert_eq!(radial.stops().len(), 2);

    // A gradient stroke is sampled as coloured triangles, not a solid midpoint.
    let stroke_gradient = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::Tris(tris) if !tris.colors.is_empty() => Some(tris),
            _ => None,
        })
        .expect("the rect gradient stroke triangles");
    assert!(
        stroke_gradient.colors.iter().all(|color| color.a > 0.9),
        "stroke opacity applies to every sampled triangle: {:?}",
        stroke_gradient.colors
    );
    assert!(
        shape.ops.iter().all(|op| !matches!(op, rune::shape::Op::Stroke { width, .. } if (*width - 2.0).abs() < 0.001)),
        "the gradient stroke keeps no midpoint solid approximation"
    );

    // A missing gradient with a trailing currentColor falls back to the text colour.
    let fallback_stroke = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::Stroke { width, color, .. } if (*width - 3.0).abs() < 0.001 => Some(*color),
            _ => None,
        })
        .expect("the missing-gradient stroke fallback");
    assert_eq!(fallback_stroke, text);

    // Empty and external paint servers fall back to a solid fill, never the network.
    let fallback_fills: Vec<rune::Color> = shape
        .ops
        .iter()
        .filter_map(|op| match op {
            rune::shape::Op::Rect { rect, color, .. } if *rect == [0.0, 0.0, 5.0, 5.0] => Some(*color),
            _ => None,
        })
        .collect();
    assert_eq!(fallback_fills, vec![text, text], "both unsupported gradients use currentColor");
}

#[test]
fn svg_gradient_stops_are_capped() {
    let mut source = String::from("<div><svg viewBox=\"0 0 10 10\"><defs><linearGradient id=\"many\">");
    for index in 0..100 {
        source.push_str(&format!("<stop offset=\"{}\" stop-color=\"#ff0000\"/>", index as f32 / 100.0));
    }
    source.push_str("</linearGradient></defs><rect width=\"10\" height=\"10\" fill=\"url(#many)\"/></svg></div>\n");
    let doc = lmdv_md::parse(&source);
    let fragment = match &doc.blocks[0] {
        lmdv_md::Block::HtmlBlock(node) => node,
        other => panic!("html block: {other:?}"),
    };
    let svg = find_html_tag(fragment, "svg").expect("svg");
    let shape = crate::html::svg_shape(svg, rune::Color::BLACK);
    let gradient = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::RectGradient { gradient, .. } => Some(gradient.as_ref()),
            _ => None,
        })
        .expect("the capped gradient fill");
    assert_eq!(gradient.stops().len(), 64, "stops are capped at Rune's limit");
}

#[test]
fn svg_defs_and_use_expand_local_references_with_translation_and_cycle_guard() {
    let doc = lmdv_md::parse(concat!(
        "<div><svg viewBox=\"0 0 100 100\">",
        "<defs>",
        "<g id=\"icon\" transform=\"translate(1,2)\"><rect x=\"0\" y=\"0\" width=\"10\" height=\"10\" fill=\"#ff0000\"/></g>",
        "<rect id=\"unused\" x=\"50\" y=\"50\" width=\"5\" height=\"5\" fill=\"#00ff00\"/>",
        "<g id=\"a\"><use href=\"#b\"/><rect x=\"0\" y=\"0\" width=\"2\" height=\"2\" fill=\"#0000ff\"/></g>",
        "<g id=\"b\"><use href=\"#a\"/></g>",
        "</defs>",
        "<use href=\"#icon\" x=\"20\" y=\"30\"/>",
        "<use xlink:href=\"#icon\" x=\"40\" y=\"0\"/>",
        "<use href=\"#a\" x=\"10\" y=\"10\"/>",
        "<use href=\"https://evil.test/x\"/>",
        "<use href=\"#missing\"/>",
        "</svg></div>\n",
    ));
    let fragment = match &doc.blocks[0] {
        lmdv_md::Block::HtmlBlock(node) => node,
        other => panic!("html block: {other:?}"),
    };
    let svg = find_html_tag(fragment, "svg").expect("the svg node");
    let shape = crate::html::svg_shape(svg, rune::Color::BLACK);
    let mut red_boxes = Vec::new();
    let mut blue_boxes = Vec::new();
    let mut green = false;
    for op in &shape.ops {
        let rune::shape::Op::Fill { points, color, .. } = op else { continue };
        let left = points.iter().map(|point| point[0]).fold(f32::INFINITY, f32::min);
        let top = points.iter().map(|point| point[1]).fold(f32::INFINITY, f32::min);
        if color.r > 0.9 && color.g < 0.1 && color.b < 0.1 {
            red_boxes.push((left, top));
        } else if color.b > 0.9 && color.r < 0.1 && color.g < 0.1 {
            blue_boxes.push((left, top));
        } else if color.g > 0.9 && color.r < 0.1 {
            green = true;
        }
    }
    assert_eq!(red_boxes.len(), 2, "two local uses of #icon: {:?}", shape.ops);
    assert!((red_boxes[0].0 - 21.0).abs() < 0.001 && (red_boxes[0].1 - 32.0).abs() < 0.001);
    assert!((red_boxes[1].0 - 41.0).abs() < 0.001 && (red_boxes[1].1 - 2.0).abs() < 0.001);
    assert_eq!(blue_boxes.len(), 1, "the cycle breaks after one draw");
    assert!((blue_boxes[0].0 - 10.0).abs() < 0.001 && (blue_boxes[0].1 - 10.0).abs() < 0.001);
    assert!(!green, "an unreferenced definition is never drawn");
}

#[test]
fn svg_object_bounding_box_gradients_use_local_bbox_and_exact_ellipses() {
    let shape = shape_from_svg(
        concat!(
            "<div><svg viewBox=\"0 0 200 100\"><defs>",
            "<linearGradient id=\"lg\"><stop offset=\"0\" stop-color=\"#ff0000\"/>",
            "<stop offset=\"1\" stop-color=\"#0000ff\"/></linearGradient>",
            "<radialGradient id=\"rg\"><stop offset=\"0\" stop-color=\"#ffffff\"/>",
            "<stop offset=\"1\" stop-color=\"#000000\"/></radialGradient>",
            "<linearGradient id=\"gt\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\" ",
            "gradientTransform=\"rotate(90 .5 .5)\"><stop offset=\"0\" stop-color=\"#ff0000\"/>",
            "<stop offset=\"1\" stop-color=\"#0000ff\"/></linearGradient>",
            "</defs>",
            "<rect x=\"1\" y=\"2\" width=\"20\" height=\"10\" fill=\"url(#lg)\" transform=\"translate(5 7) rotate(90)\"/>",
            "<rect x=\"0\" y=\"0\" width=\"40\" height=\"10\" fill=\"url(#rg)\" transform=\"rotate(90)\"/>",
            "<rect x=\"0\" y=\"0\" width=\"40\" height=\"20\" fill=\"url(#gt)\"/>",
            "</svg></div>\n",
        ),
        rune::Color::BLACK,
    );

    // Local bbox [1,2,20,10], then the shape transform moves the gradient with
    // the rotated rect: local endpoints (1,2) and (21,2) become (3,8) and (3,28).
    let linear = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::FillGradient { gradient, .. } => match gradient.kind() {
                rune::shape::GradientKind::Linear { start, .. }
                    if close_to(start[0], 3.0) && close_to(start[1], 8.0) =>
                {
                    Some(gradient.as_ref())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("rotated rect linear gradient");
    match linear.kind() {
        rune::shape::GradientKind::Linear { start, end } => {
            assert!(close_to(start[0], 3.0) && close_to(start[1], 8.0), "start: {start:?}");
            assert!(close_to(end[0], 3.0) && close_to(end[1], 28.0), "end: {end:?}");
        }
        other => panic!("expected linear gradient: {other:?}"),
    }

    // Radial objectBoundingBox gradient on the rotated 40x10 rect: the local
    // ellipse (radii 20, 5 about (20, 5)) rotates 90 degrees to centre (-5, 20).
    let radial = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::FillGradient { gradient, .. } => match gradient.kind() {
                rune::shape::GradientKind::Radial { center, .. } if close_to(center[0], -5.0) => {
                    Some(gradient.as_ref())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("rotated rect radial gradient");
    match radial.kind() {
        rune::shape::GradientKind::Radial { center, radius, rotation } => {
            assert!(close_to(center[0], -5.0) && close_to(center[1], 20.0), "center: {center:?}");
            assert!(close_to(radius[0], 20.0) && close_to(radius[1], 5.0), "radii: {radius:?}");
            assert!(close_to(rotation, FRAC_PI_2), "rotation: {rotation}");
        }
        other => panic!("expected radial gradient: {other:?}"),
    }

    // objectBoundingBox gradientTransform applies before the bounding-box map:
    // rotating the unit horizontal gradient 90 degrees about (.5,.5) maps its
    // endpoints (0,0)-(1,0) to (1,0)-(1,1), then the 40x20 bbox gives (40,0)-(40,20).
    let transformed = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::RectGradient { rect, gradient, .. } if *rect == [0.0, 0.0, 40.0, 20.0] => {
                Some(gradient.as_ref())
            }
            _ => None,
        })
        .expect("gradientTransform rect fill");
    match transformed.kind() {
        rune::shape::GradientKind::Linear { start, end } => {
            assert!(close_to(start[0], 40.0) && close_to(start[1], 0.0), "start: {start:?}");
            assert!(close_to(end[0], 40.0) && close_to(end[1], 20.0), "end: {end:?}");
        }
        other => panic!("expected linear gradient: {other:?}"),
    }
}

#[test]
fn svg_use_symbol_and_nested_svg_viewbox_sizing_scales_and_translates() {
    let shape = shape_from_svg(
        concat!(
            "<div><svg viewBox=\"0 0 100 100\"><defs>",
            "<symbol id=\"meet\" viewBox=\"0 0 10 10\"><rect x=\"0\" y=\"0\" width=\"10\" height=\"10\" fill=\"#ff0000\"/></symbol>",
            "<symbol id=\"stretch\" viewBox=\"0 0 10 10\" preserveAspectRatio=\"none\">",
            "<rect x=\"0\" y=\"0\" width=\"10\" height=\"10\" fill=\"#00ff00\"/></symbol>",
            "<symbol id=\"novb\"><rect x=\"0\" y=\"0\" width=\"10\" height=\"10\" fill=\"#ff00ff\"/></symbol>",
            "<symbol id=\"full\" viewBox=\"0 0 10 10\"><rect x=\"0\" y=\"0\" width=\"10\" height=\"10\" fill=\"#00ffff\"/></symbol>",
            "<svg id=\"nested\" viewBox=\"0 0 10 10\"><rect x=\"0\" y=\"0\" width=\"10\" height=\"10\" fill=\"#0000ff\"/></svg>",
            "<g id=\"plain\"><rect x=\"0\" y=\"0\" width=\"10\" height=\"10\" fill=\"#ffff00\"/></g>",
            "</defs>",
            "<use href=\"#meet\" x=\"5\" y=\"7\" width=\"40\" height=\"20\"/>",
            "<use href=\"#stretch\" x=\"0\" y=\"0\" width=\"40\" height=\"20\"/>",
            "<use href=\"#nested\" x=\"10\" y=\"20\" width=\"20\" height=\"20\"/>",
            "<use href=\"#plain\" x=\"1\" y=\"2\" width=\"50\" height=\"50\"/>",
            "<use href=\"#novb\" x=\"3\" y=\"4\" width=\"100\" height=\"100\"/>",
            "<use href=\"#full\" x=\"5\" y=\"5\"/>",
            "</svg></div>\n",
        ),
        rune::Color::BLACK,
    );
    let find_bounds = |matches: &dyn Fn(rune::Color) -> bool| -> [f32; 4] {
        shape
            .ops
            .iter()
            .find_map(|op| match op {
                rune::shape::Op::Fill { points, color, .. } if matches(*color) => {
                    let mut min_x = f32::INFINITY;
                    let mut min_y = f32::INFINITY;
                    let mut max_x = f32::NEG_INFINITY;
                    let mut max_y = f32::NEG_INFINITY;
                    for point in points {
                        min_x = min_x.min(point[0]);
                        min_y = min_y.min(point[1]);
                        max_x = max_x.max(point[0]);
                        max_y = max_y.max(point[1]);
                    }
                    Some([min_x, min_y, max_x - min_x, max_y - min_y])
                }
                _ => None,
            })
            .expect("expected fill bounds")
    };
    let bounds = |target: &str| {
        let expected = rune::color::hex(target).expect("valid hex");
        find_bounds(&|color| {
            (color.r - expected.r).abs() < 0.001
                && (color.g - expected.g).abs() < 0.001
                && (color.b - expected.b).abs() < 0.001
        })
    };

    // xMidYMid meet in 40x20: scale 2, centred x offset 10, then use x/y (5,7).
    let red = bounds("#ff0000");
    assert!(close_to(red[0], 15.0) && close_to(red[1], 7.0), "meet origin: {red:?}");
    assert!(close_to(red[2], 20.0) && close_to(red[3], 20.0), "meet size: {red:?}");

    // preserveAspectRatio="none" stretches the 10x10 viewBox to 40x20.
    let green = bounds("#00ff00");
    assert!(close_to(green[0], 0.0) && close_to(green[1], 0.0), "stretch origin: {green:?}");
    assert!(close_to(green[2], 40.0) && close_to(green[3], 20.0), "stretch size: {green:?}");

    // A referenced nested <svg> keeps its viewBox content scaled into 20x20 at (10,20).
    let blue = bounds("#0000ff");
    assert!(close_to(blue[0], 10.0) && close_to(blue[1], 20.0), "nested svg origin: {blue:?}");
    assert!(close_to(blue[2], 20.0) && close_to(blue[3], 20.0), "nested svg size: {blue:?}");

    // Width/height on a <use> of a plain group only translate; sizing is ignored.
    let yellow = bounds("#ffff00");
    assert!(close_to(yellow[0], 1.0) && close_to(yellow[1], 2.0), "plain use origin: {yellow:?}");
    assert!(close_to(yellow[2], 10.0) && close_to(yellow[3], 10.0), "plain use unscaled: {yellow:?}");

    // A <symbol> without a viewBox does not scale its coordinate system.
    let magenta = bounds("#ff00ff");
    assert!(close_to(magenta[0], 3.0) && close_to(magenta[1], 4.0), "no-viewBox symbol origin: {magenta:?}");
    assert!(close_to(magenta[2], 10.0) && close_to(magenta[3], 10.0), "no-viewBox symbol unscaled: {magenta:?}");

    // A <use> with no width/height defaults to 100% of the 100x100 viewport.
    let cyan = bounds("#00ffff");
    assert!(close_to(cyan[0], 5.0) && close_to(cyan[1], 5.0), "default symbol use origin: {cyan:?}");
    assert!(close_to(cyan[2], 100.0) && close_to(cyan[3], 100.0), "default symbol use size: {cyan:?}");
}

#[test]
fn svg_css_rules_specificity_inheritance_styles_and_stop_colors_apply() {
    let shape = shape_from_svg(
        concat!(
            "<div><svg viewBox=\"0 0 80 60\">",
            "<style>",
            "rect { stroke-width: 1 }",
            ".hot { fill: #ff0000; stroke-width: 3 }",
            "#special { fill: #0000ff }",
            ".grp { fill: #ff8000; stroke-linecap: square; stroke-width: 4 }",
            ".same { fill: #00ffff }",
            "rect.same { fill: #ff00ff }",
            ".order { fill: #00ffff }",
            ".order { fill: #ff00ff }",
            ".dashed { stroke: #000000; stroke-width: 2; stroke-dasharray: 4 2; stroke-dashoffset: 1; stroke-linecap: butt }",
            ".painted { fill: url(#g) }",
            "stop.s0 { stop-color: #00ff00 }",
            "</style>",
            "<defs><linearGradient id=\"g\"><stop offset=\"0\" class=\"s0\"/>",
            "<stop offset=\"1\" stop-color=\"#0000ff\"/></linearGradient></defs>",
            "<rect x=\"0\" y=\"0\" width=\"10\" height=\"10\" fill=\"#ffff00\" class=\"hot\"/>",
            "<rect x=\"10\" y=\"0\" width=\"10\" height=\"10\" class=\"hot\" style=\"fill:#123456\"/>",
            "<rect id=\"special\" class=\"hot\" x=\"20\" y=\"0\" width=\"10\" height=\"10\"/>",
            "<g class=\"grp\"><rect x=\"30\" y=\"0\" width=\"10\" height=\"10\"/></g>",
            "<rect class=\"same\" x=\"0\" y=\"10\" width=\"10\" height=\"10\" fill=\"none\"/>",
            "<rect class=\"order\" x=\"10\" y=\"10\" width=\"10\" height=\"10\"/>",
            "<line x1=\"0\" y1=\"30\" x2=\"20\" y2=\"30\" class=\"dashed\"/>",
            "<rect x=\"0\" y=\"20\" width=\"10\" height=\"10\" fill=\"url(#g)\"/>",
            "<rect class=\"painted\" x=\"40\" y=\"0\" width=\"10\" height=\"10\"/>",
            "</svg></div>\n",
        ),
        rune::Color::BLACK,
    );
    let rect_color = |rect_target: [f32; 4]| -> rune::Color {
        shape
            .ops
            .iter()
            .find_map(|op| match op {
                rune::shape::Op::Rect { rect, color, .. } if *rect == rect_target => Some(*color),
                rune::shape::Op::RectGradient { rect, .. } if *rect == rect_target => None,
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing rect {rect_target:?} in {:?}", shape.ops))
    };
    let hex = |value: &str| rune::color::hex(value).expect("hex");
    assert_eq!(rect_color([0.0, 0.0, 10.0, 10.0]), hex("#ff0000"), "CSS class beats presentation fill");
    assert_eq!(rect_color([10.0, 0.0, 10.0, 10.0]), hex("#123456"), "inline style wins");
    assert_eq!(rect_color([20.0, 0.0, 10.0, 10.0]), hex("#0000ff"), "id specificity beats class");
    assert_eq!(rect_color([30.0, 0.0, 10.0, 10.0]), hex("#ff8000"), "group fill inherits to child");
    assert_eq!(rect_color([0.0, 10.0, 10.0, 10.0]), hex("#ff00ff"), "compound selector beats class and fill=none attr");
    assert_eq!(rect_color([10.0, 10.0, 10.0, 10.0]), hex("#ff00ff"), "later equal-specificity rule wins");

    let styled = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::StrokeStyled(styled) => Some(styled.as_ref()),
            _ => None,
        })
        .expect("CSS dashed line is styled");
    assert_eq!(styled.style.dash_array(), &[4.0, 2.0]);
    assert!(close_to(styled.style.dash_offset(), 1.0));
    assert_eq!(styled.style.cap(), rune::shape::LineCap::Butt);
    assert!(close_to(styled.width, 2.0));

    let gradient = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::RectGradient { rect, gradient, .. } if *rect == [0.0, 20.0, 10.0, 10.0] => {
                Some(gradient.as_ref())
            }
            _ => None,
        })
        .expect("gradient-filled rect");
    assert_eq!(gradient.stops().len(), 2);
    assert_eq!(gradient.stops()[0].1, hex("#00ff00"), "CSS stop-color applies");
    assert_eq!(gradient.stops()[1].1, hex("#0000ff"));

    let css_gradient = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::RectGradient { rect, gradient, .. } if *rect == [40.0, 0.0, 10.0, 10.0] => {
                Some(gradient.as_ref())
            }
            _ => None,
        })
        .expect("CSS fill:url(#g) resolves the local gradient");
    assert_eq!(css_gradient.stops()[0].1, hex("#00ff00"));
}

#[test]
fn svg_gradient_strokes_sample_colors_and_keep_dashes() {
    let shape = shape_from_svg(
        concat!(
            "<div><svg viewBox=\"0 0 100 20\"><defs>",
            "<linearGradient id=\"g\" gradientUnits=\"userSpaceOnUse\" x1=\"0\" y1=\"0\" x2=\"100\" y2=\"0\">",
            "<stop offset=\"0\" stop-color=\"#ff0000\"/><stop offset=\"1\" stop-color=\"#0000ff\"/></linearGradient>",
            "</defs>",
            "<line x1=\"0\" y1=\"5\" x2=\"100\" y2=\"5\" stroke=\"url(#g)\" stroke-width=\"4\"/>",
            "<path d=\"M0 15 L100 15\" fill=\"none\" stroke=\"url(#g)\" stroke-width=\"2\" ",
            "stroke-dasharray=\"10 5\" stroke-linecap=\"round\"/>",
            "</svg></div>\n",
        ),
        rune::Color::BLACK,
    );
    let tris: Vec<&rune::shape::TrisOp> = shape
        .ops
        .iter()
        .filter_map(|op| match op {
            rune::shape::Op::Tris(tris) => Some(tris.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(tris.len(), 2, "line and dashed path gradient strokes are triangle meshes");
    assert!(
        shape.ops.iter().all(|op| !matches!(op, rune::shape::Op::Stroke { .. } | rune::shape::Op::StrokeStyled(_)))
    );

    let line = &tris[0];
    assert!(line.colors.len() >= 8, "long line is subdivided for sampling: {}", line.colors.len());
    let mut samples: Vec<(f32, rune::Color)> = line
        .colors
        .iter()
        .enumerate()
        .map(|(index, color)| {
            let points = &line.points[index * 3..index * 3 + 3];
            let x = (points[0][0] + points[1][0] + points[2][0]) / 3.0;
            (x, *color)
        })
        .collect();
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    let left = samples.first().expect("left triangle").1;
    let right = samples.last().expect("right triangle").1;
    assert!(left.r > left.b, "left sample is red-ish: {left:?}");
    assert!(right.b > right.r, "right sample is blue-ish: {right:?}");
    let distinct = samples.iter().filter(|(_, color)| color.r < 0.95 && color.b < 0.95).count();
    assert!(
        distinct > 4,
        "the gradient is sampled across the stroke: {distinct} mixed of {} triangles: {:?}",
        line.colors.len(),
        samples.iter().take(12).collect::<Vec<_>>()
    );

    let dashed = &tris[1];
    assert!(!dashed.colors.is_empty(), "dashed gradient stroke still draws");
    assert!(dashed.points.len() >= 6, "dashed stroke has triangle geometry");
    let first = dashed.colors[0];
    let last = *dashed.colors.last().expect("last color");
    assert!(
        (first.r - last.r).abs() > 0.05 || (first.b - last.b).abs() > 0.05,
        "dash triangles carry sampled gradient colors: {first:?} .. {last:?}"
    );
}

#[test]
fn svg_gradient_stroke_overflow_falls_back_to_midpoint_solid() {
    let d = format!("M0 0 {}", "C0 30000 30000 30000 30000 0 ".repeat(5));
    let source = format!(
        concat!(
            "<div><svg viewBox=\"0 0 30000 10\"><defs>",
            "<linearGradient id=\"g\" gradientUnits=\"userSpaceOnUse\" x1=\"0\" y1=\"0\" x2=\"30000\" y2=\"0\">",
            "<stop offset=\"0\" stop-color=\"#ff0000\"/><stop offset=\"1\" stop-color=\"#0000ff\"/></linearGradient>",
            "</defs><path d=\"{}\" fill=\"none\" stroke=\"url(#g)\" stroke-width=\"2\"/></svg></div>\n"
        ),
        d
    );
    let shape = shape_from_svg(&source, rune::Color::BLACK);
    assert!(
        shape.ops.iter().all(|op| !matches!(op, rune::shape::Op::Tris(_))),
        "over-budget gradient stroke does not emit sampled triangles"
    );
    let color = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::Stroke { width, color, .. } if close_to(*width, 2.0) => Some(*color),
            _ => None,
        })
        .expect("over-budget gradient stroke falls back to a solid midpoint stroke");
    assert!(color.r > 0.1 && color.b > 0.1, "midpoint of red->blue is purple-ish: {color:?}");
}

#[test]
fn svg_radial_focal_spread_and_clip_path_stay_bounded_and_unsupported() {
    let shape = shape_from_svg(
        concat!(
            "<div><svg viewBox=\"0 0 40 40\">",
            "<defs><radialGradient id=\"r\" cx=\"0.5\" cy=\"0.5\" r=\"0.5\" fx=\"0.2\" fy=\"0.3\" spreadMethod=\"reflect\">",
            "<stop offset=\"0\" stop-color=\"#ffffff\"/><stop offset=\"1\" stop-color=\"#000000\"/></radialGradient>",
            "<clipPath id=\"c\"><rect width=\"5\" height=\"5\"/></clipPath></defs>",
            "<rect x=\"0\" y=\"0\" width=\"40\" height=\"40\" fill=\"url(#r)\" clip-path=\"url(#c)\" ",
            "style=\"clip-path: url(#c); fill: url(#r)\"/>",
            "</svg></div>\n",
        ),
        rune::Color::BLACK,
    );
    let gradient = shape
        .ops
        .iter()
        .find_map(|op| match op {
            rune::shape::Op::RectGradient { gradient, .. } => Some(gradient.as_ref()),
            _ => None,
        })
        .expect("radial gradient fill");
    match gradient.kind() {
        rune::shape::GradientKind::Radial { center, radius, rotation } => {
            assert!(close_to(center[0], 20.0) && close_to(center[1], 20.0), "center: {center:?}");
            assert!(close_to(radius[0], 20.0) && close_to(radius[1], 20.0), "radius: {radius:?}");
            assert!(rotation.abs() < 0.01);
        }
        other => panic!("expected radial gradient: {other:?}"),
    }
    assert!(
        shape
            .ops
            .iter()
            .any(|op| matches!(op, rune::shape::Op::RectGradient { rect, .. } if *rect == [0.0, 0.0, 40.0, 40.0])),
        "clip-path is ignored and the gradient rect stays unclipped"
    );
    assert!(
        shape.ops.iter().all(|op| !matches!(op, rune::shape::Op::Rect { rect, .. } if *rect == [0.0, 0.0, 5.0, 5.0])),
        "clipPath children are not drawn as shapes"
    );
}

#[test]
fn an_open_details_card_starts_open_and_its_toggle_key_is_distinct() {
    let closed_state = Scene::new("<details open><summary>More</summary>Body</details>\n").render();
    let card = closed_state.by_key("details").expect("the details card");
    assert_eq!(card.expanded, Some(true), "the source's `open` wins without app state");
    assert!(closed_state.has_text("Body"));

    // The app stores a set of open keys, so a default-open card uses a
    // `:closed` key: an all-open state closes it on the first press.
    let toggled = Scene::new("<details open><summary>More</summary>Body</details>\n").details(true).render();
    assert_eq!(toggled.by_key("details").expect("card").expanded, Some(false));
}

#[test]
fn inline_picture_picks_its_source_by_scheme_and_draws_once() {
    let source = concat!(
        "<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png 1x\">",
        "<img src=\"light.png\"></picture>\n",
    );
    let light = Scene::new(source).render();
    let dark = Scene::new(source).dark().render();
    assert_eq!(light.texts().iter().filter(|text| text.ends_with(".png")).count(), 1);
    assert_eq!(dark.texts().iter().filter(|text| text.ends_with(".png")).count(), 1);
    assert!(light.has_text("light.png"), "{:?}", light.texts());
    assert!(dark.has_text("dark.png"), "{:?}", dark.texts());
}

#[test]
fn a_details_card_owns_its_body_after_a_blank_line() {
    let tree = Scene::new("<details><summary>More</summary>\n\nBody text\n\n</details>\n").details(true).render();
    assert_eq!(tree.elements.iter().filter(|element| element.key.as_deref() == Some("details")).count(), 1);
    let card = tree.by_key("details").expect("the single card");
    assert_eq!(card.expanded, Some(true));
    assert!(tree.has_text("Body text"), "the body is inside the card");
}
