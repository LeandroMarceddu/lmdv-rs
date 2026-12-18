//! GitHub's tagfilter and the allowed HTML subset.
//!
//! Raw HTML is parsed with html5ever into a throwaway tree, then converted to
//! [`HtmlNode`] with an allowlist: unknown tags keep their children as text,
//! `script`/`style`/`iframe`/`object`/`embed`/`noscript` drop the element and
//! its content, and no attribute outside the security list survives. Inside
//! `<svg>`, a `<style>` element and inline `style` attributes keep only a
//! bounded, safe subset of SVG presentation declarations (never scripts,
//! `@import`, CSS escapes or non-local URLs).

use std::borrow::Cow;

use html5ever::interface::QualName;
use html5ever::tendril::TendrilSink;
use html5ever::{ParseOpts, local_name, ns, parse_fragment};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use crate::model::{HtmlChild, HtmlNode, HtmlTag, ImageBlock, PictureSource, SrcSetCandidate};

/// GitHub's tagfilter set: these tags change how the HTML parser reads the
/// rest of the page, so they are escaped to text instead (M-21).
const FILTERED: &[&str] =
    &["title", "textarea", "style", "xmp", "iframe", "noembed", "noframes", "script", "plaintext", "noscript"];

/// Elements whose content is dropped entirely (§5.4).
const DROPPED: &[&str] = &["script", "style", "iframe", "object", "embed", "noscript", "template"];

/// SVG elements kept in the allowed tree as marked `<span>` nodes (L-12 /
/// OI-195). The frozen `HtmlTag` enum has no geometry variants, so the marker
/// is an internal attribute, never a URL. Definitions (`defs`, gradients,
/// stops) stay in the tree for the renderer to resolve; they are never drawn
/// directly.
const SVG_ELEMENTS: &[&str] = &[
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "path",
    "g",
    "defs",
    "use",
    "symbol",
    "svg",
    "lineargradient",
    "radialgradient",
    "stop",
];
pub(crate) const SVG_SHAPE_ATTR: &str = "data-lmdv-shape";

/// Geometry, paint and gradient-definition attributes that may survive on an
/// SVG shape or definition. Event handlers, URLs other than local `#id`/SVG
/// link references, CSS escapes and non-local `url()` paint servers are
/// refused; long path/point lists and CSS are capped below.
const SVG_ATTRS: &[&str] = &[
    "x",
    "y",
    "width",
    "height",
    "rx",
    "ry",
    "cx",
    "cy",
    "r",
    "fx",
    "fy",
    "x1",
    "y1",
    "x2",
    "y2",
    "points",
    "d",
    "transform",
    "gradienttransform",
    "gradientunits",
    "spreadmethod",
    "fill",
    "stroke",
    "stroke-width",
    "fill-rule",
    "opacity",
    "fill-opacity",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "viewbox",
    "preserveaspectratio",
    "color",
    "id",
    "offset",
    "stop-color",
    "stop-opacity",
];

/// CSS limits for the SVG `<style>` subset. Rules, selectors, declarations and
/// values are bounded so a hostile sheet cannot grow the tree or work per node.
const MAX_SVG_CSS_BYTES: usize = 8192;
const MAX_SVG_CSS_RULES: usize = 64;
const MAX_SVG_CSS_DECLARATIONS: usize = 256;
const MAX_SVG_CSS_RULE_DECLARATIONS: usize = 32;
const MAX_SVG_CSS_VALUE_LEN: usize = 128;
const MAX_SVG_CSS_SELECTOR_LEN: usize = 128;
const MAX_SVG_CSS_SELECTOR_PARTS: usize = 8;
const MAX_SVG_CLASS_TOKENS: usize = 16;
const MAX_SVG_CLASS_LEN: usize = 64;

/// The presentation properties the SVG CSS subset may set. Both declarations
/// and presentation attributes share this list.
const SVG_CSS_PROPERTIES: &[&str] = &[
    "fill",
    "stroke",
    "stroke-width",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "fill-rule",
    "opacity",
    "fill-opacity",
    "stroke-opacity",
    "stop-color",
    "stop-opacity",
    "color",
];

/// Escape the `<` of GitHub-filtered tags. Inside an open `<svg>` element the
/// `<style>` tag is left for the SVG subtree converter, which keeps only its
/// bounded safe CSS subset; every other filtered tag (scripts included) is
/// still escaped everywhere.
pub(crate) fn tagfilter(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut out: Option<String> = None;
    let mut copied = 0;
    let mut index = 0;
    let mut svg_depth = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        let mut name_start = index + 1;
        let closing = bytes.get(name_start) == Some(&b'/');
        if closing {
            name_start += 1;
        }
        let mut name_end = name_start;
        while name_end < bytes.len() && bytes[name_end].is_ascii_alphabetic() {
            name_end += 1;
        }
        let name = &text[name_start..name_end];
        let terminated =
            bytes.get(name_end).is_none_or(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'));
        if !name.is_empty() && terminated {
            let is_style = name.eq_ignore_ascii_case("style");
            let filtered = FILTERED.iter().any(|tag| tag.eq_ignore_ascii_case(name)) && !(is_style && svg_depth > 0);
            if filtered {
                let target = out.get_or_insert_with(|| String::with_capacity(text.len() + 16));
                target.push_str(&text[copied..index]);
                target.push_str("&lt;");
                copied = index + 1;
            }
            if name.eq_ignore_ascii_case("svg") {
                if closing {
                    svg_depth = svg_depth.saturating_sub(1);
                } else {
                    svg_depth += 1;
                }
            }
        }
        index = name_end.max(index + 1);
    }
    match out {
        Some(mut target) => {
            target.push_str(&text[copied..]);
            Cow::Owned(target)
        }
        None => Cow::Borrowed(text),
    }
}

/// Whether a tag belongs to the tagfilter set.
pub(crate) fn is_filtered_tag(name: &str) -> bool {
    FILTERED.iter().any(|tag| tag.eq_ignore_ascii_case(name))
}

/// Parse a raw HTML block into the allowed subset.
pub(crate) fn parse_block(raw: &str) -> Option<HtmlNode> {
    let filtered = tagfilter(raw);
    let dom = parse_fragment(
        RcDom::default(),
        ParseOpts::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        Vec::new(),
        false,
    )
    .one(filtered.into_owned());
    let children = fragment_children(&dom);
    let converted = convert_children(&children);
    let meaningful = converted.iter().any(|child| match child {
        HtmlChild::Node(_) => true,
        HtmlChild::Text(text) => !text.trim().is_empty(),
    });
    if !meaningful {
        return None;
    }
    Some(HtmlNode::fragment(converted))
}

/// The children parsed inside the fragment's synthetic `html` root.
fn fragment_children(dom: &RcDom) -> Vec<Handle> {
    let document = dom.document.children.borrow();
    let Some(root) = document.first() else { return Vec::new() };
    root.children.borrow().clone()
}

fn convert_children(children: &[Handle]) -> Vec<HtmlChild> {
    convert_children_in(children, false)
}

fn convert_children_in(children: &[Handle], in_svg: bool) -> Vec<HtmlChild> {
    let mut out = Vec::new();
    for child in children {
        out.extend(stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, || convert_node_in(child, in_svg)));
    }
    out
}

fn convert_node_in(node: &Handle, in_svg: bool) -> Vec<HtmlChild> {
    match &node.data {
        NodeData::Text { contents } => {
            let text = contents.borrow().to_string();
            if text.is_empty() { Vec::new() } else { vec![HtmlChild::Text(text)] }
        }
        NodeData::Element { name, attrs, .. } => {
            let name = name.local.as_ref();
            let lower = name.to_ascii_lowercase();
            // Clip/mask definitions are unsupported; dropping the container
            // keeps their children from drawing as ordinary shapes.
            if in_svg && matches!(lower.as_str(), "clippath" | "mask") {
                return Vec::new();
            }
            // `<style>` inside `<svg>` is an SVG stylesheet node, not the
            // dropped HTML element: only its bounded safe CSS declaration
            // subset survives, with no attributes or element children.
            if in_svg && lower == "style" {
                let mut raw = String::new();
                if !collect_style_text(node, &mut raw, MAX_SVG_CSS_BYTES + 1) {
                    return Vec::new();
                }
                let Some(css) = sanitize_svg_css(&raw) else { return Vec::new() };
                if css.is_empty() {
                    return Vec::new();
                }
                return vec![HtmlChild::Node(HtmlNode {
                    tag: HtmlTag::Span,
                    attrs: vec![(SVG_SHAPE_ATTR.to_owned(), "style".to_owned())],
                    children: vec![HtmlChild::Text(css)],
                    srcset: Vec::new(),
                })];
            }
            if DROPPED.iter().any(|tag| tag.eq_ignore_ascii_case(name)) {
                return Vec::new();
            }
            let raw_attrs: Vec<(String, String)> =
                attrs.borrow().iter().map(|attr| (attr.name.local.to_string(), attr.value.to_string())).collect();
            // Inside `<svg>`, shapes keep their geometry and presentation
            // attributes in a marked span. The marker is internal and the same
            // URL policy as every other element still applies to `href`.
            if in_svg && SVG_ELEMENTS.iter().any(|tag| tag.eq_ignore_ascii_case(&lower)) {
                let shape = lower;
                let mut kept = vec![(SVG_SHAPE_ATTR.to_owned(), shape.clone())];
                kept.extend(filter_svg_attrs(&shape, raw_attrs));
                let nested =
                    matches!(shape.as_str(), "g" | "defs" | "lineargradient" | "radialgradient" | "symbol" | "svg");
                let children = convert_children_in(&node.children.borrow(), nested);
                return vec![HtmlChild::Node(HtmlNode {
                    tag: HtmlTag::Span,
                    attrs: kept,
                    children,
                    srcset: Vec::new(),
                })];
            }
            let Some(tag) = allowed_tag(name) else {
                // Unknown tag: keep its children as text, as GitHub does.
                return convert_children_in(&node.children.borrow(), in_svg);
            };
            let (attrs, srcset) =
                if tag == HtmlTag::Svg { filter_svg_root_attrs(raw_attrs) } else { filter_attrs(tag, raw_attrs) };
            let children = convert_children_in(&node.children.borrow(), in_svg || tag == HtmlTag::Svg);
            vec![HtmlChild::Node(HtmlNode { tag, attrs, children, srcset })]
        }
        _ => Vec::new(),
    }
}

/// The SVG subset's attribute filter. `href` follows the ordinary safe-URL
/// policy for links, but `<use>` and gradient inheritance accept only local
/// `#id` references. Numbers, colours, classes and safe CSS declarations are
/// bounded, and everything else is refused.
fn filter_svg_attrs(element: &str, attrs: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut kept = Vec::new();
    for (name, value) in attrs {
        let name = name.to_ascii_lowercase();
        if name == "href" || name == "xlink:href" {
            let local_element = matches!(element, "use" | "lineargradient" | "radialgradient");
            let url = if local_element { filter_local_ref(&value) } else { sanitize_url(HtmlTag::Svg, "href", &value) };
            if let Some(url) = url {
                kept.push(("href".to_owned(), url));
            }
            continue;
        }
        if name == "id" {
            let value = value.trim();
            if !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control) {
                kept.push(("id".to_owned(), value.to_owned()));
            }
            continue;
        }
        if name == "class" {
            if let Some(classes) = sanitize_svg_class(&value) {
                kept.push(("class".to_owned(), classes));
            }
            continue;
        }
        if name == "style" {
            if let Some(style) = sanitize_svg_style_attr(&value) {
                kept.push(("style".to_owned(), style));
            }
            continue;
        }
        if !SVG_ATTRS.contains(&name.as_str()) {
            continue;
        }
        if let Some(pair) = filter_svg_presentation_attr(&name, &value) {
            kept.push(pair);
        }
    }
    kept
}

/// Attribute validation shared by SVG shape/definition elements and the root
/// `<svg>` element.
fn filter_svg_presentation_attr(name: &str, value: &str) -> Option<(String, String)> {
    let cap = match name {
        "d" | "points" => 4096,
        "gradienttransform" => 256,
        _ => 128,
    };
    if value.len() > cap || value.chars().any(|ch| ch.is_control() && !ch.is_whitespace()) {
        return None;
    }
    if matches!(name, "fill" | "stroke" | "stop-color" | "color") && !safe_svg_paint(value) {
        return None;
    }
    Some((name.to_owned(), value.to_owned()))
}

/// The root `<svg>` keeps both the ordinary HTML-safe attributes and the SVG
/// geometry/presentation subset (including safe class, id, style and paint).
fn filter_svg_root_attrs(attrs: Vec<(String, String)>) -> (Vec<(String, String)>, Vec<SrcSetCandidate>) {
    let (mut kept, srcset) = filter_attrs(HtmlTag::Svg, attrs.clone());
    for (name, value) in filter_svg_attrs("svg", attrs) {
        if let Some(existing) = kept.iter_mut().find(|(key, _)| key == &name) {
            existing.1 = value;
        } else {
            kept.push((name, value));
        }
    }
    (kept, srcset)
}

/// Collect the raw text of a `<style>` element, bounded before sanitizing.
fn collect_style_text(node: &Handle, out: &mut String, cap: usize) -> bool {
    let mut stack = vec![node.clone()];
    while let Some(current) = stack.pop() {
        let children = current.children.borrow().clone();
        for child in children.into_iter().rev() {
            match &child.data {
                NodeData::Text { contents } => {
                    let text = contents.borrow();
                    if out.len().saturating_add(text.len()) > cap {
                        return false;
                    }
                    out.push_str(&text);
                }
                NodeData::Element { .. } => stack.push(child),
                _ => {}
            }
        }
    }
    true
}

/// Safe class tokens for SVG elements and CSS `.class` matching.
fn sanitize_svg_class(value: &str) -> Option<String> {
    let mut classes: Vec<&str> = Vec::new();
    for token in value.split_whitespace() {
        if classes.len() >= MAX_SVG_CLASS_TOKENS {
            break;
        }
        if token.len() > MAX_SVG_CLASS_LEN {
            continue;
        }
        let bytes = token.as_bytes();
        let Some(&first) = bytes.first() else { continue };
        if !is_css_ident_start(first) || !bytes[1..].iter().all(|byte| is_css_ident_continue(*byte)) {
            continue;
        }
        if !classes.contains(&token) {
            classes.push(token);
        }
    }
    (!classes.is_empty()).then(|| classes.join(" "))
}

fn is_css_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'-')
}

fn is_css_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

/// Characters or tokens refused anywhere in SVG CSS: escapes (so they cannot
/// spell `url`, `expression`, `@import` or a script scheme), at-rules,
/// comments, markup delimiters and `!important`.
fn css_has_forbidden(raw: &str) -> bool {
    raw.contains('\\')
        || raw.contains('@')
        || raw.contains("/*")
        || raw.contains("*/")
        || raw.contains('<')
        || raw.contains('>')
        || raw.contains('!')
        || raw.chars().any(|ch| ch.is_control() && !ch.is_whitespace())
}

fn css_value_has_forbidden(value: &str) -> bool {
    if css_has_forbidden(value) {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    ["expression", "javascript", "vbscript", "data:", "behavior", "-moz-binding", "/*", "*/"]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn css_number(value: &str, allow_percent: bool) -> bool {
    let value = value.trim();
    if value.is_empty() || value.len() > MAX_SVG_CSS_VALUE_LEN {
        return false;
    }
    let (number, percent) = match value.strip_suffix('%') {
        Some(number) => (number.trim(), true),
        None => (value.strip_suffix("px").unwrap_or(value).trim(), false),
    };
    if percent && !allow_percent {
        return false;
    }
    number.parse::<f32>().is_ok_and(|number| number.is_finite())
}

fn css_dasharray_valid(value: &str) -> bool {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("inherit") {
        return true;
    }
    let mut count = 0usize;
    for token in value.split(|ch: char| ch == ',' || ch.is_whitespace()).filter(|token| !token.is_empty()) {
        count += 1;
        if count > 64 {
            return false;
        }
        let token = token.trim();
        let number = token.strip_suffix("px").unwrap_or(token);
        if !number.parse::<f32>().is_ok_and(|number| number.is_finite() && number >= 0.0) {
            return false;
        }
    }
    count > 0
}

fn sanitize_svg_css_value(name: &str, raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() || value.len() > MAX_SVG_CSS_VALUE_LEN || css_value_has_forbidden(value) {
        return None;
    }
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = collapsed.to_ascii_lowercase();
    let ok = match name {
        "fill" | "stroke" | "stop-color" | "color" => safe_svg_paint(&collapsed),
        "stroke-width" | "stroke-dashoffset" | "stroke-miterlimit" => css_number(&collapsed, false),
        "opacity" | "fill-opacity" | "stroke-opacity" | "stop-opacity" => css_number(&collapsed, true),
        "stroke-dasharray" => css_dasharray_valid(&collapsed),
        "stroke-linecap" => matches!(lower.as_str(), "butt" | "round" | "square" | "inherit"),
        "stroke-linejoin" => matches!(lower.as_str(), "miter" | "round" | "bevel" | "inherit"),
        "fill-rule" => matches!(lower.as_str(), "nonzero" | "evenodd" | "inherit"),
        _ => false,
    };
    ok.then_some(collapsed)
}

fn sanitize_svg_declarations(body: &str, max: usize) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for part in body.split(';') {
        if out.len() >= max {
            break;
        }
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((name, value)) = part.split_once(':') else { continue };
        let name = name.trim().to_ascii_lowercase();
        if !SVG_CSS_PROPERTIES.contains(&name.as_str()) {
            continue;
        }
        let Some(value) = sanitize_svg_css_value(&name, value) else { continue };
        if let Some(existing) = out.iter_mut().find(|(key, _)| key == &name) {
            existing.1 = value;
        } else {
            out.push((name, value));
        }
    }
    out
}

fn join_svg_declarations(declarations: &[(String, String)]) -> String {
    declarations.iter().map(|(name, value)| format!("{name}:{value}")).collect::<Vec<_>>().join(";")
}

/// Sanitize an inline SVG `style` attribute into canonical declarations; an
/// empty or unsafe declaration list yields `None`.
fn sanitize_svg_style_attr(value: &str) -> Option<String> {
    if value.len() > MAX_SVG_CSS_BYTES || css_has_forbidden(value) {
        return None;
    }
    let declarations = sanitize_svg_declarations(value, MAX_SVG_CSS_RULE_DECLARATIONS);
    if declarations.is_empty() { None } else { Some(join_svg_declarations(&declarations)) }
}

fn valid_svg_selector(selector: &str) -> bool {
    if selector.is_empty()
        || selector.len() > MAX_SVG_CSS_SELECTOR_LEN
        || selector.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    let bytes = selector.as_bytes();
    let Some(&first) = bytes.first() else { return false };
    let mut index = 0usize;
    let mut parts = 0usize;
    if first == b'*' {
        index = 1;
        parts = 1;
    } else if first.is_ascii_alphabetic() {
        index = 1;
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'-' | b'_')) {
            index += 1;
        }
        if index > 32 {
            return false;
        }
        parts = 1;
    }
    while index < bytes.len() {
        let prefix = bytes[index];
        if !matches!(prefix, b'.' | b'#') {
            return false;
        }
        index += 1;
        let Some(&start_byte) = bytes.get(index) else { return false };
        if !is_css_ident_start(start_byte) {
            return false;
        }
        let start = index;
        index += 1;
        while index < bytes.len() && is_css_ident_continue(bytes[index]) {
            index += 1;
        }
        if index - start > MAX_SVG_CLASS_LEN {
            return false;
        }
        parts += 1;
        if parts > MAX_SVG_CSS_SELECTOR_PARTS {
            return false;
        }
    }
    parts > 0
}

fn sanitize_svg_selectors(raw: &str, remaining: usize) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        if out.len() >= remaining {
            break;
        }
        let selector = part.trim();
        if valid_svg_selector(selector) {
            out.push(selector.to_owned());
        }
    }
    out
}

fn strip_svg_css_comments(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find("*/")?;
        out.push(' ');
        rest = &after[end + 2..];
    }
    if rest.contains("*/") {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

fn skip_svg_css_at_rule(rest: &str) -> &str {
    let body = rest.strip_prefix('@').unwrap_or(rest);
    let semi = body.find(';');
    let brace = body.find('{');
    match (semi, brace) {
        (Some(semi), Some(brace)) if semi < brace => &body[semi + 1..],
        (_, Some(brace)) => {
            let after = &body[brace + 1..];
            match after.find('}') {
                Some(end) => after[end + 1..].trim_start(),
                None => "",
            }
        }
        (Some(semi), None) => &body[semi + 1..],
        (None, None) => "",
    }
}

/// Sanitize an SVG `<style>` stylesheet. Only simple compound selectors and
/// the presentation-property allowlist survive; at-rules are skipped and CSS
/// escapes, external `url()` values, `expression()`, comments around unsafe
/// tokens and malformed rules are refused declaration-by-declaration.
fn sanitize_svg_css(raw: &str) -> Option<String> {
    if raw.len() > MAX_SVG_CSS_BYTES
        || raw.contains('<')
        || raw.contains('>')
        || raw.contains('!')
        || raw.chars().any(|ch| ch.is_control() && !ch.is_whitespace())
    {
        return None;
    }
    let cleaned = strip_svg_css_comments(raw)?;
    let mut rules: Vec<String> = Vec::new();
    let mut rest = cleaned.trim();
    let mut selectors_total = 0usize;
    let mut declarations_total = 0usize;
    while !rest.is_empty() && rules.len() < MAX_SVG_CSS_RULES {
        if rest.starts_with('@') {
            rest = skip_svg_css_at_rule(rest).trim_start();
            continue;
        }
        let Some(open) = rest.find('{') else { break };
        let selector_raw = rest[..open].trim();
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else { break };
        let body = &after_open[..close];
        rest = after_open[close + 1..].trim_start();
        if selector_raw.is_empty() || body.contains('{') {
            continue;
        }
        let remaining_selectors = MAX_SVG_CSS_RULES.saturating_sub(selectors_total);
        let selectors = sanitize_svg_selectors(selector_raw, remaining_selectors);
        if selectors.is_empty() {
            continue;
        }
        let remaining_declarations =
            MAX_SVG_CSS_DECLARATIONS.saturating_sub(declarations_total).min(MAX_SVG_CSS_RULE_DECLARATIONS);
        if remaining_declarations == 0 {
            break;
        }
        let declarations = sanitize_svg_declarations(body, remaining_declarations);
        if declarations.is_empty() {
            continue;
        }
        selectors_total += selectors.len();
        declarations_total += declarations.len();
        rules.push(format!("{} {{ {} }}", selectors.join(", "), join_svg_declarations(&declarations)));
    }
    (!rules.is_empty()).then(|| rules.join("\n"))
}

/// Paint values may be plain colours or local `url(#id)` paint servers;
/// script schemes and external paint URLs never survive the filter.
fn safe_svg_paint(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    if lower.contains("javascript:") || lower.contains("vbscript:") || lower.contains("data:") {
        return false;
    }
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("url(") {
        let after = &rest[at + 4..];
        let inner = after.split(')').next().unwrap_or(after).trim().trim_matches(|ch| ch == '"' || ch == '\'');
        if !inner.starts_with('#')
            || inner.len() < 2
            || inner.len() > 129
            || inner.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return false;
        }
        rest = after;
    }
    true
}

/// A local SVG fragment reference (`#id`) for `<use>` and gradient `href`
/// inheritance. External URLs, script schemes and empty ids are refused.
fn filter_local_ref(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() < 2 || value.len() > 129 || !value.starts_with('#') {
        return None;
    }
    if value[1..].chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return None;
    }
    Some(value.to_owned())
}

/// Map a tag name to the allowlist.
pub(crate) fn allowed_tag(name: &str) -> Option<HtmlTag> {
    Some(match name.to_ascii_lowercase().as_str() {
        "a" => HtmlTag::A,
        "abbr" => HtmlTag::Abbr,
        "area" => HtmlTag::Area,
        "b" => HtmlTag::B,
        "blockquote" => HtmlTag::Blockquote,
        "br" => HtmlTag::Br,
        "code" => HtmlTag::Code,
        "del" => HtmlTag::Del,
        "details" => HtmlTag::Details,
        "div" => HtmlTag::Div,
        "em" => HtmlTag::Em,
        "figcaption" => HtmlTag::Figcaption,
        "figure" => HtmlTag::Figure,
        "i" => HtmlTag::I,
        "img" => HtmlTag::Img,
        "ins" => HtmlTag::Ins,
        "kbd" => HtmlTag::Kbd,
        "li" => HtmlTag::Li,
        "mark" => HtmlTag::Mark,
        "map" => HtmlTag::Map,
        "ol" => HtmlTag::Ol,
        "p" => HtmlTag::P,
        "picture" => HtmlTag::Picture,
        "pre" => HtmlTag::Pre,
        "s" => HtmlTag::S,
        "source" => HtmlTag::Source,
        "span" => HtmlTag::Span,
        "strong" => HtmlTag::Strong,
        "sub" => HtmlTag::Sub,
        "summary" => HtmlTag::Summary,
        "sup" => HtmlTag::Sup,
        "svg" => HtmlTag::Svg,
        "table" => HtmlTag::Table,
        "tbody" => HtmlTag::Tbody,
        "td" => HtmlTag::Td,
        "tfoot" => HtmlTag::Tfoot,
        "th" => HtmlTag::Th,
        "thead" => HtmlTag::Thead,
        "tr" => HtmlTag::Tr,
        "u" => HtmlTag::U,
        "ul" => HtmlTag::Ul,
        "video" => HtmlTag::Video,
        "audio" => HtmlTag::Audio,
        "track" => HtmlTag::Track,
        _ => return None,
    })
}

/// Apply the attribute allowlist and pull `srcset` out into candidates.
pub(crate) fn filter_attrs(
    tag: HtmlTag,
    attrs: impl IntoIterator<Item = (String, String)>,
) -> (Vec<(String, String)>, Vec<SrcSetCandidate>) {
    const ALLOWED: &[&str] = &[
        "href",
        "src",
        "alt",
        "title",
        "width",
        "height",
        "media",
        "type",
        "start",
        "colspan",
        "rowspan",
        "align",
        "poster",
        "controls",
        "loop",
        "muted",
        "preload",
        "kind",
        "srclang",
        "label",
        "default",
        "id",
        "class",
        "usemap",
        "name",
        "shape",
        "coords",
        "open",
        "viewbox",
        "preserveaspectratio",
    ];
    let mut kept = Vec::new();
    let mut srcset = Vec::new();
    for (name, value) in attrs {
        let name = name.to_ascii_lowercase();
        match name.as_str() {
            "srcset" if matches!(tag, HtmlTag::Img | HtmlTag::Source) => {
                // Defense in depth: resolution refuses unsafe candidates too,
                // but none may outlive the attribute filter (OI-146). The
                // descriptor and candidate shape stay as written.
                srcset = parse_srcset(&value)
                    .into_iter()
                    .filter_map(|candidate| {
                        // M-26: a network or device candidate is off limits and is
                        // dropped here, not left for the resolver. A local spelling
                        // (including `///abs`) stays as written.
                        if is_off_limits_url(&candidate.url) {
                            return None;
                        }
                        let url = sanitize_url(tag, "src", &candidate.url)?;
                        Some(SrcSetCandidate { url, descriptor: candidate.descriptor })
                    })
                    .collect();
            }
            "class" => {
                let classes: Vec<&str> = value
                    .split_whitespace()
                    .filter(|class| matches!(*class, "gh-dark-mode-only" | "gh-light-mode-only"))
                    .collect();
                if !classes.is_empty() {
                    kept.push(("class".to_owned(), classes.join(" ")));
                }
            }
            "id" => {
                let value = value.trim();
                if !value.is_empty() {
                    let namespaced = if value.starts_with("user-content-") {
                        value.to_owned()
                    } else {
                        format!("user-content-{value}")
                    };
                    kept.push(("id".to_owned(), namespaced));
                }
            }
            "href" | "src" | "poster" | "xlink:href" => {
                // L-12: SVG's `xlink:href` names the same destination as
                // `href`, so both spellings reach the inline link parser and a
                // future link menu under one name.
                let name = if name == "xlink:href" { "href".to_owned() } else { name };
                if let Some(url) = sanitize_url(tag, &name, &value) {
                    kept.push((name, url));
                }
            }
            _ if ALLOWED.contains(&name.as_str()) => kept.push((name, value)),
            _ => {}
        }
    }
    (kept, srcset)
}

/// Whether a URL names another computer or a device instead of a local path
/// (M-26): `//host/share`, a UNC spelling, or a Windows drive.
///
/// A `///abs` spelling is an ordinary absolute path, as in `links.rs`.
fn is_off_limits_url(url: &str) -> bool {
    if (url.starts_with("//") && !url.starts_with("///")) || url.starts_with(r"\\") {
        return true;
    }
    let bytes = url.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn sanitize_url(tag: HtmlTag, name: &str, value: &str) -> Option<String> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("vbscript:") {
        return None;
    }
    if lower.starts_with("data:") {
        let image_slot = matches!(tag, HtmlTag::Img | HtmlTag::Source | HtmlTag::Video | HtmlTag::Audio);
        if !(image_slot && name == "src" && lower.starts_with("data:image/")) {
            return None;
        }
    }
    Some(value.to_owned())
}

/// HTML-spec-like `srcset` candidates: the URL ends at whitespace, trailing
/// commas end a candidate, and commas may appear inside a URL (M-26).
pub(crate) fn parse_srcset(value: &str) -> Vec<SrcSetCandidate> {
    let mut candidates = Vec::new();
    let mut rest = value.trim_start();
    while !rest.is_empty() {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix(',') {
            rest = after;
            continue;
        }
        let url_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let mut url = &rest[..url_end];
        let trailing = url.bytes().rev().take_while(|byte| *byte == b',').count();
        if trailing > 0 {
            url = &url[..url.len() - trailing];
            if !url.is_empty() {
                candidates.push(SrcSetCandidate { url: url.to_owned(), descriptor: None });
            }
            rest = &rest[url_end..];
            continue;
        }
        let after = &rest[url_end..];
        match after.find(',') {
            Some(comma) => {
                let descriptor = after[..comma].trim();
                if !url.is_empty() {
                    candidates.push(SrcSetCandidate {
                        url: url.to_owned(),
                        descriptor: (!descriptor.is_empty()).then(|| descriptor.to_owned()),
                    });
                }
                rest = &after[comma + 1..];
            }
            None => {
                let descriptor = after.trim();
                if !url.is_empty() {
                    candidates.push(SrcSetCandidate {
                        url: url.to_owned(),
                        descriptor: (!descriptor.is_empty()).then(|| descriptor.to_owned()),
                    });
                }
                rest = "";
            }
        }
    }
    candidates
}

/// Turn an HTML `<img>` or `<picture>` into the block image model.
pub(crate) fn image_from_html(node: &HtmlNode) -> Option<ImageBlock> {
    let (img, picture) = match node.tag {
        HtmlTag::Img => (node, None),
        HtmlTag::Picture => {
            let mut img = None;
            for child in &node.children {
                if let HtmlChild::Node(node) = child
                    && node.tag == HtmlTag::Img
                {
                    img = Some(node);
                }
            }
            (img?, Some(node))
        }
        _ => return None,
    };
    let mut sources = Vec::new();
    if let Some(picture) = picture {
        for child in &picture.children {
            if let HtmlChild::Node(node) = child
                && node.tag == HtmlTag::Source
            {
                sources.push(PictureSource {
                    media: node.attr("media").map(str::to_owned),
                    mime: node.attr("type").map(str::to_owned),
                    srcset: node.srcset.clone(),
                });
            }
        }
    }
    Some(ImageBlock {
        src: img.attr("src").unwrap_or_default().to_owned(),
        alt: img.attr("alt").unwrap_or_default().to_owned(),
        title: img.attr("title").map(str::to_owned),
        srcset: img.srcset.clone(),
        picture: sources,
        source: 0..0,
        line: 0,
    })
}

/// Whether a raw inline tag belongs to the tagfilter set.
///
/// Inline `<style>` is left to the inline builder's dropped-element handling
/// rather than escaped into prose: an inline `<svg>` re-parses its source
/// slice through the SVG subtree converter, and CSS must not leak as text.
pub(crate) fn is_filtered_tag_name(raw: &str) -> bool {
    let inner = raw.strip_prefix('<').unwrap_or(raw);
    let inner = inner.strip_prefix('/').unwrap_or(inner);
    let name_end = inner.find(|ch: char| !ch.is_ascii_alphanumeric()).unwrap_or(inner.len());
    name_end > 0 && !inner[..name_end].eq_ignore_ascii_case("style") && is_filtered_tag(&inner[..name_end])
}

/// One parsed inline HTML tag.
#[derive(Clone, Debug, Default)]
pub(crate) struct ParsedTag {
    /// Lowercase tag name.
    pub name: String,
    /// A closing tag (`</kbd>`).
    pub closing: bool,
    /// Attributes, in source order.
    pub attrs: Vec<(String, String)>,
}

/// Parse one inline HTML tag; `None` for comments, doctypes and garbage.
pub(crate) fn parse_tag(raw: &str) -> Option<ParsedTag> {
    let inner = raw.strip_prefix('<')?.strip_suffix('>')?;
    let inner = inner.trim();
    if inner.is_empty() || inner.starts_with(['!', '?']) {
        return None;
    }
    let (closing, rest) = match inner.strip_prefix('/') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, inner),
    };
    let name_end = rest.find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-')).unwrap_or(rest.len());
    if name_end == 0 {
        return None;
    }
    let name = rest[..name_end].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut index = name_end;
    let bytes = rest.as_bytes();
    while index < bytes.len() {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let attr_start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() && !matches!(bytes[index], b'=' | b'>' | b'/')
        {
            index += 1;
        }
        if attr_start == index {
            index += 1;
            continue;
        }
        let attr_name = rest[attr_start..index].to_ascii_lowercase();
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let mut value = String::new();
        if bytes.get(index) == Some(&b'=') {
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            if let Some(quote) = bytes.get(index).copied().filter(|byte| matches!(byte, b'"' | b'\'')) {
                index += 1;
                let value_start = index;
                while index < bytes.len() && bytes[index] != quote {
                    index += 1;
                }
                value = decode_entities(&rest[value_start..index]);
                index += usize::from(index < bytes.len());
            } else {
                let value_start = index;
                while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'>' {
                    index += 1;
                }
                value = decode_entities(&rest[value_start..index]);
            }
        }
        attrs.push((attr_name, value));
    }
    Some(ParsedTag { name, closing, attrs })
}

fn decode_entities(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        rest = &rest[index..];
        let Some(semicolon) = rest.find(';') else { break };
        let entity = &rest[1..semicolon];
        match decode_entity(entity) {
            Some(decoded) => {
                out.push_str(&decoded);
                rest = &rest[semicolon + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Decode one entity body (the text between `&` and `;`), for attribute
/// values and for the source-map repair of entity-heavy inline runs (OI-025).
/// Unknown names are left for the caller to keep verbatim.
pub(crate) fn decode_entity(entity: &str) -> Option<String> {
    let ch = match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '\u{a9}',
        "reg" => '\u{ae}',
        "trade" => '\u{2122}',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        "hellip" => '\u{2026}',
        "laquo" => '\u{ab}',
        "raquo" => '\u{bb}',
        "cent" => '\u{a2}',
        "pound" => '\u{a3}',
        "yen" => '\u{a5}',
        "euro" => '\u{20ac}',
        "sect" => '\u{a7}',
        "deg" => '\u{b0}',
        "plusmn" => '\u{b1}',
        "times" => '\u{d7}',
        "divide" => '\u{f7}',
        "bull" => '\u{2022}',
        "middot" => '\u{b7}',
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            char::from_u32(u32::from_str_radix(&entity[2..], 16).ok()?)?
        }
        _ if entity.starts_with('#') => char::from_u32(entity[1..].parse::<u32>().ok()?)?,
        _ => return None,
    };
    Some(ch.to_string())
}
