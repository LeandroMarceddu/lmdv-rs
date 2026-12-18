//! The allowed HTML subset (M-21–M-23, M-27, M-29).
//!
//! `lmdv-md` has already applied GitHub's tagfilter and the attribute allowlist
//! and produced a plain [`lmdv_md::HtmlNode`] tree; this module maps that tree
//! to native elements. It is not a browser: there is no CSS engine, and a tag
//! with no native equivalent keeps its children as text.
//!
//! Block media uses an optional caller-supplied player ([`crate::MediaResolver`]):
//! a resolved, non-failed player draws as a native Rune `Player`; without one,
//! or on `PlayerState::Failed`, a card naming the source keeps the
//! “Open externally” action (M-27). Subtitle and caption `<track>` children are
//! collected for the resolver, and active cue text is drawn below the native
//! video frame (M-28).

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};

use lmdv_md::{
    Align, HtmlChild, HtmlNode, HtmlTag, ImageBlock, Inline, InlineLink, InlineObject, InlineObjectKind, InlineSpan,
    InlineStyle, SrcSetCandidate, Table,
};
use rune::shape::{
    FillRule, Gradient, GradientKind, LineCap, LineJoin, Path, Shape, StrokeStyle, SvgPathSink, expand_stroke,
    parse_svg_path,
};
use rune::{Color, El, Span, col, el, rich, row, text};

use crate::block::Renderer;
use crate::inline::InlineOptions;

impl Renderer<'_> {
    /// A block-level HTML fragment.
    pub(crate) fn html_block(&self, node: &HtmlNode, block: usize) -> El {
        let key = self.doc.block_key(block).map(|_| "html".to_owned()).unwrap_or_else(|| format!("html-{block}"));
        match node.tag {
            HtmlTag::Fragment | HtmlTag::Div | HtmlTag::P => self.html_children(node, &key, block),
            HtmlTag::Figure => self.html_figure(node, block),
            HtmlTag::Figcaption => self.html_figcaption(node),
            HtmlTag::Details => self.html_details(node, &key),
            HtmlTag::Table => self.html_table(node),
            HtmlTag::Ul | HtmlTag::Ol => self.html_list(node),
            HtmlTag::Blockquote => self.html_quote(node),
            HtmlTag::Pre => self.html_pre(node),
            HtmlTag::Img => self.html_image(node, block),
            HtmlTag::Picture => match self.best_picture_candidate(node).filter(|n| n.tag == HtmlTag::Img) {
                Some(img) => self.image_block(&self.image_block_from(img)),
                None => self.html_children(node, &key, block),
            },
            HtmlTag::Svg => self.html_svg(node, &key),
            HtmlTag::Video => self.html_media(node, "video"),
            HtmlTag::Audio => self.html_media(node, "audio"),
            _ => {
                // An inline-ish element on its own line still reads as a paragraph.
                let inline = self.inline_from_node(node);
                self.inline(&inline, InlineOptions::new(self.theme.body, self.theme.text))
            }
        }
    }

    /// `<figure>`: a block container for its image/content and the caption
    /// `<figcaption>`. The caption names the figure in the accessibility tree.
    fn html_figure(&self, node: &HtmlNode, block: usize) -> El {
        let caption = node.children.iter().find_map(|child| match child {
            HtmlChild::Node(child) if child.tag == HtmlTag::Figcaption => {
                let text = child.text().split_whitespace().collect::<Vec<_>>().join(" ");
                (!text.is_empty()).then_some(text)
            }
            _ => None,
        });
        let mut figure = col().key("figure").role("figure").w_full();
        if let Some(label) = caption {
            figure = figure.label(label);
        }
        figure.child(self.html_children(node, "figure-body", block))
    }

    /// `<figcaption>`: its inline content as a small, muted caption.
    fn html_figcaption(&self, node: &HtmlNode) -> El {
        let inline = self.inline_from_node(node);
        if inline.is_empty() {
            return col().key("caption").w_full().h(0.0);
        }
        col()
            .key("caption")
            .w_full()
            .pt(4.0)
            .child(self.inline(&inline, InlineOptions::new(self.theme.small, self.theme.muted)))
    }

    /// Children in order: runs of inline content become one paragraph, block
    /// children are drawn as blocks.
    fn html_children(&self, node: &HtmlNode, key: &str, block: usize) -> El {
        // L-12: an image map's `<map>` is metadata, and an `<img usemap>` may
        // come before it in the same fragment. Collect the block's maps once,
        // before any picture is drawn.
        self.ensure_maps(node, block);
        let mut outer = col().key(key).w_full();
        let mut pending = Inline::default();
        let mut blocks: Vec<El> = Vec::new();
        for (index, child) in node.children.iter().enumerate() {
            match child {
                HtmlChild::Text(text) => push_text(&mut pending, text),
                HtmlChild::Node(child) if is_block_tag(child.tag) => {
                    flush_inline(self, &mut pending, &mut blocks);
                    let part = format!("part-{index}");
                    blocks.push(col().key(part).w_full().child(self.html_block(child, block)));
                }
                HtmlChild::Node(child) => {
                    let mut stack = Vec::new();
                    push_node(&mut pending, child, &mut stack);
                }
            }
        }
        flush_inline(self, &mut pending, &mut blocks);
        for (index, block) in blocks.into_iter().enumerate() {
            let mt = if index == 0 { 0.0 } else { 8.0 };
            outer = outer.child(col().w_full().mt(mt).child(block));
        }
        outer
    }

    /// `<details>`: a compact card. Its body shows when the app reports the key
    /// open, or initially when the source wrote `open` (OI-026). A blank line
    /// no longer cuts the card's body off: the parser keeps the whole
    /// `<details>` span in one HTML node.
    fn html_details(&self, node: &HtmlNode, block_key: &str) -> El {
        let base = format!("details:{block_key}:{:x}", node_hash(node));
        // The state is a set of open keys. A default-open card uses a separate
        // `:closed` key so the first press really closes it and the next opens
        // it again, without needing the app to pre-seed its state.
        let default_open = node.attr("open").is_some();
        let (key, open) = if default_open {
            let closed = format!("{base}:closed");
            let open = !self.opts.open_for(&closed);
            (closed, open)
        } else {
            let open = self.opts.open_for(&base);
            (base, open)
        };
        let summary = node.children.iter().find_map(|child| match child {
            HtmlChild::Node(child) if child.tag == HtmlTag::Summary => Some(child.text()),
            _ => None,
        });
        let title = summary.clone().unwrap_or_else(|| self.theme.labels.details.clone());
        let label = if title.is_empty() { self.theme.labels.details.clone() } else { title };
        let title_text = text(label.clone())
            .font(self.theme.small)
            .color(self.theme.text)
            .link(rune::Link::new(0..label.len(), crate::details_toggle(&key)));
        let mut title_text = title_text;
        if let Some(wire) = &self.opts.wires.link {
            title_text = wire(title_text);
        }
        let mut card = col()
            .key("details")
            .role("note")
            .label(label)
            .expanded(open)
            .w_full()
            .radius(self.theme.radius)
            .fill(self.theme.code_fill)
            .border(0.5, self.theme.code_border)
            .border_layout()
            .px(12.0)
            .py(8.0)
            .child(title_text);
        if open {
            let mut inline = Inline::default();
            let mut stack = Vec::new();
            for child in &node.children {
                match child {
                    HtmlChild::Node(child) if child.tag == HtmlTag::Summary => {}
                    HtmlChild::Node(child) => push_node(&mut inline, child, &mut stack),
                    HtmlChild::Text(text) => push_text(&mut inline, text),
                }
            }
            if !inline.is_empty() {
                card = card.child(self.inline(&inline, InlineOptions::new(self.theme.body, self.theme.text)).pt(6.0));
            }
        }
        card
    }

    /// An HTML table mapped onto the document table renderer.
    fn html_table(&self, node: &HtmlNode) -> El {
        let mut rows: Vec<Vec<&HtmlNode>> = Vec::new();
        collect_rows(node, &mut rows);
        let mut head: Vec<Inline> = Vec::new();
        let mut body: Vec<Vec<Inline>> = Vec::new();
        let mut aligns: Vec<Align> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let cells: Vec<Inline> = row.iter().map(|cell| self.inline_from_node(cell)).collect();
            if index == 0 && (row.iter().any(|cell| cell.tag == HtmlTag::Th) || head.is_empty()) {
                aligns = row.iter().map(|cell| html_align(cell.attr("align"))).collect();
                head = cells;
            } else {
                body.push(cells);
            }
        }
        let table = Table { align: aligns, head, rows: body, source: 0..0, line: 0 };
        self.table(&table)
    }

    /// A `<ul>`/`<ol>`: a marker column and each item's inline content.
    fn html_list(&self, node: &HtmlNode) -> El {
        let ordered = node.tag == HtmlTag::Ol;
        let start = node.attr("start").and_then(|s| s.parse::<u64>().ok()).unwrap_or(1);
        let mut list = col().key("list").role("list").w_full();
        let mut index = 0usize;
        for child in &node.children {
            let HtmlChild::Node(item) = child else { continue };
            if item.tag != HtmlTag::Li {
                continue;
            }
            let marker = if ordered { format!("{}.", start + index as u64) } else { "•".to_owned() };
            let inline = self.inline_from_node(item);
            let items =
                node.children.iter().filter(|c| matches!(c, HtmlChild::Node(n) if n.tag == HtmlTag::Li)).count();
            list = list.child(
                row()
                    .key(format!("i{index}"))
                    .role("listitem")
                    .position_in_set(index + 1, items)
                    .w_full()
                    .gap(4.0)
                    .mt(if index == 0 { 0.0 } else { 2.0 })
                    .child(
                        text(marker)
                            .font(self.theme.body)
                            .color(self.theme.muted)
                            .w(self.theme.list_indent - 4.0)
                            .align(rune::Align::End)
                            .a11y_hidden(),
                    )
                    .child(
                        self.inline(
                            &inline,
                            InlineOptions::new(self.theme.body, self.theme.text)
                                .breaks(if index == 0 { 2 } else { 1 }, 1)
                                .copy_prefix(if ordered {
                                    format!("{}. ", start + index as u64)
                                } else {
                                    "- ".to_owned()
                                }),
                        )
                        .grow(1.0)
                        .shrink(),
                    ),
            );
            index += 1;
        }
        list
    }

    fn html_quote(&self, node: &HtmlNode) -> El {
        let inline = self.inline_from_node(node);
        let body = self.inline(&inline, InlineOptions::new(self.theme.body, self.theme.text));
        row()
            .key("quote")
            .role("blockquote")
            .w_full()
            .child(col().w(3.0).h_full().fill(self.theme.quote_rule))
            .child(col().key("body").grow(1.0).shrink().pl(14.0).child(body))
    }

    fn html_pre(&self, node: &HtmlNode) -> El {
        let lang = node.children.iter().find_map(|child| match child {
            HtmlChild::Node(child) if child.tag == HtmlTag::Code => child
                .attr("class")
                .and_then(|class| class.split_whitespace().find_map(|part| part.strip_prefix("language-")))
                .map(str::to_owned),
            _ => None,
        });
        self.code_block(lang.as_deref(), &node.text(), "code", None)
    }

    /// An `<img>`, with its image map's `<area>` hit boxes when it names one
    /// (L-12).
    ///
    /// Without a map, or without an [`AreaWire`](crate::AreaWire), this is the
    /// ordinary block picture. With both, the picture keeps its media wire and
    /// transparent link boxes are pinned over it at the areas' scaled geometry;
    /// `circle` and `poly` get the box around their points (Rune has no shaped
    /// hit region), and the exact source geometry rides on
    /// [`AreaRef`](crate::AreaRef).
    fn html_image(&self, node: &HtmlNode, block: usize) -> El {
        let image = self.image_block_from(node);
        // An image map is a safe-subset feature only when the picture, the map
        // and a handler all exist. A missing picture draws its placeholder, and
        // a hit box over it would open a link for a picture nobody sees.
        let map = node
            .attr("usemap")
            .map(str::trim)
            .and_then(|name| name.strip_prefix('#'))
            .filter(|name| !name.is_empty())
            .and_then(|name| self.map_areas(name, block));
        let (Some((map_name, areas)), Some(wire)) = (map, self.opts.wires.area.as_ref()) else {
            return self.image_block(&image);
        };
        let (src, alt, title) = self.image_source(&image);
        let Some((drawn, box_)) = self.drawn_image(src, alt, title) else {
            return self.image_block(&image);
        };
        let block_key = self.doc.block_key(block).map(str::to_owned).unwrap_or_else(|| format!("b{block}"));
        let mut frame = el().key("image-map").w(box_.width).h(box_.height).child(drawn);
        for (index, area) in areas.iter().enumerate() {
            let Some(href) = area.attr("href").filter(|href| !href.is_empty()) else { continue };
            let shape = area_shape(area.attr("shape"));
            let coords = area_coords(area.attr("coords"));
            let hit = area_hit_box(shape, &coords, box_.natural, box_.width, box_.height);
            if hit[2] <= 0.0 || hit[3] <= 0.0 {
                continue;
            }
            let label = area
                .attr("alt")
                .filter(|alt| !alt.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| href.to_owned());
            let reference = crate::AreaRef {
                block: block_key.clone(),
                map: map_name.clone(),
                dest: href.to_owned(),
                alt: label.clone(),
                shape,
                coords,
                hit_box: hit,
            };
            let hit_box = el()
                .key(format!("area-{index}"))
                .absolute(hit[0], hit[1])
                .size(hit[2], hit[3])
                .role("link")
                .label(label)
                .focusable(true)
                .cursor(rune::Cursor::Pointer);
            frame = frame.child(wire(hit_box, &reference));
        }
        frame
    }

    /// An inline `<svg>` fragment (L-12, OI-195).
    ///
    /// The parser keeps the safe subset: `<a>`/`xlink:href` links (both stored
    /// as `href`), any text, and geometry/presentation attributes of the
    /// supported shapes. Shapes paint through `El::shape` inside a labelled
    /// group; link text stays below the drawing so its runs keep their clicks.
    /// An SVG with no drawable shapes or text stays a labelled group rather
    /// than an empty box.
    fn html_svg(&self, node: &HtmlNode, key: &str) -> El {
        let shape = svg_shape(node, self.theme.text);
        let label = "SVG".to_owned();
        let mut group = col().key(format!("{key}-svg")).role("group").label(label).w_full();
        if shape.is_empty() {
            let inline = self.inline_from_node(node);
            if inline.text.trim().is_empty() {
                return group.h(0.0);
            }
            return group.child(self.inline(&inline, InlineOptions::new(self.theme.body, self.theme.text)));
        }
        let [width, height] = svg_size(node);
        group = group.child(col().key("drawing").w(width).h(height).shape(shape));
        let inline = self.inline_from_node(node);
        if !inline.text.trim().is_empty() {
            group = group.child(
                col()
                    .key("links")
                    .w(width)
                    .child(self.inline(&inline, InlineOptions::new(self.theme.body, self.theme.text)))
                    .mt(2.0),
            );
        }
        group
    }

    /// Collects the block's `<map>` nodes once per block (L-12).
    fn ensure_maps(&self, node: &HtmlNode, block: usize) {
        let mut maps = self.html_maps.borrow_mut();
        if maps.0 == block && !maps.1.is_empty() {
            return;
        }
        maps.0 = block;
        maps.1.clear();
        collect_maps(node, &mut maps.1);
    }

    /// The named map's name and `<area>` children, from the block's maps.
    fn map_areas(&self, name: &str, block: usize) -> Option<(String, Vec<HtmlNode>)> {
        let maps = self.html_maps.borrow();
        if maps.0 != block {
            return None;
        }
        let map = maps.1.iter().find(|map| map.attr("name").is_some_and(|candidate| candidate == name))?;
        let areas = map
            .children
            .iter()
            .filter_map(|child| match child {
                HtmlChild::Node(child) if child.tag == HtmlTag::Area => Some(child.clone()),
                _ => None,
            })
            .collect();
        Some((name.to_owned(), areas))
    }

    /// A block `<video>`/`<audio>`: a native player when one resolves and is
    /// healthy, otherwise the existing placeholder card with its prominent
    /// “Open externally” chip.
    fn html_media(&self, node: &HtmlNode, kind: &str) -> El {
        let src = node_src(node).unwrap_or_default();
        let poster = node.attr("poster").unwrap_or_default();
        let label = if src.is_empty() { format!("<{kind}>") } else { src.to_owned() };
        let media_kind = if kind == "video" { crate::MediaKind::Video } else { crate::MediaKind::Audio };
        let tracks = subtitle_tracks(node);
        self.opts.media.set_subtitle_tracks(src, &tracks);
        let player = self.opts.media.player(src, media_kind);
        let decision = playback_decision(player.as_ref().map(|player| player.state()));
        if decision == PlaybackDecision::Play
            && let Some(player) = player
        {
            let cues = self.opts.media.active_subtitle_cues(src, player.time());
            let selected = self.opts.media.selected_subtitle_track(src);
            return self.native_media_card(
                src,
                kind,
                &label,
                poster,
                player.natural_size(),
                &cues,
                &tracks,
                selected,
                |frame| frame.video(&player, rune::SurfaceFit::Fit),
            );
        }
        // A missing player, or one in `PlayerState::Failed`: the placeholder
        // card exactly as it was before players existed, with the chip first.
        let mut card = col()
            .key("media")
            .role("group")
            .label(format!("{kind}: {label}"))
            .w_full()
            .radius(self.theme.radius)
            .fill(self.theme.code_fill)
            .border(0.5, self.theme.code_border)
            .border_layout()
            .px(12.0)
            .py(10.0)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .child(text(format!("{kind}: {label}")).font(self.theme.body).color(self.theme.text).grow(1.0))
                    .child(self.action_chip(&self.theme.labels.open_externally, crate::media_link(src))),
            );
        if !src.is_empty() {
            card = card.child(self.action_chip(&self.theme.labels.open_externally, crate::media_link(src)).mt(6.0));
        }
        if !poster.is_empty() {
            card = self.media_poster_card(card, poster);
        }
        card
    }

    /// Draws a resolved poster image in a placeholder card; an unresolved one
    /// keeps the small textual note.
    fn media_poster_card(&self, mut card: El, poster: &str) -> El {
        if let Some((drawn, _)) = self.drawn_image(poster, "", "") {
            card = card.child(col().key("media-poster").w_full().pt(6.0).items_center().justify_center().child(drawn));
        } else {
            card = card.child(text(format!("Poster: {poster}")).font(self.theme.small).color(self.theme.faint).pt(4.0));
        }
        card
    }

    /// The native-player branch: an aspect-ratio frame keyed stably from `src`,
    /// with the player surface, active subtitle cues overlaid at their WebVTT
    /// placement and styling, track selector chips, and the external-open chip.
    ///
    /// `attach` places the player into the sized box (`El::video` in
    /// [`Self::html_media`]); keeping it a closure lets the box, key, chip and
    /// cue elements be tested without constructing a `rune::Player`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn native_media_card(
        &self,
        src: &str,
        kind: &str,
        label: &str,
        poster: &str,
        natural: Option<(u32, u32)>,
        cues: &[crate::SubtitleCue],
        tracks: &[crate::SubtitleTrack],
        selected_track: Option<usize>,
        attach: impl FnOnce(El) -> El,
    ) -> El {
        let (width, height) = media_box(natural, self.opts.width);
        let mut frame_box = col().key(format!("media-frame:{src}")).w(width).h(height);
        if !poster.is_empty()
            && let Some((drawn, _)) = self.drawn_image(poster, "", "")
        {
            frame_box = frame_box.child(
                col()
                    .key("media-poster")
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .child(drawn),
            );
        }
        frame_box = frame_box.child(attach(el().key(format!("media-player:{src}")).w(width).h(height)));
        for (index, cue) in cues.iter().enumerate() {
            if cue.text.trim().is_empty() {
                continue;
            }
            frame_box = frame_box.child(self.subtitle_cue(&format!("{src}:{index}"), cue, cues.len() == 1));
        }
        let mut card = col()
            .key("media")
            .role("group")
            .label(format!("{kind}: {label}"))
            .w_full()
            .radius(self.theme.radius)
            .fill(self.theme.code_fill)
            .border(0.5, self.theme.code_border)
            .border_layout()
            .px(12.0)
            .py(10.0)
            .child(frame_box);
        if tracks.len() > 1 {
            let mut chips = row().key(format!("media-subtitle-tracks:{src}")).w_full().gap(4.0).flex_wrap().pt(6.0);
            for (index, track) in tracks.iter().enumerate() {
                let label = media_track_label(track);
                let chip = self
                    .action_chip(&label, crate::subtitle_track_link(src, index))
                    .key(format!("media-subtitle-track:{src}:{index}"))
                    .color(if selected_track == Some(index) { self.theme.accent } else { self.theme.muted });
                chips = chips.child(chip);
            }
            card = card.child(chips);
        }
        if !src.is_empty() {
            card = card.child(self.action_chip(&self.theme.labels.open_externally, crate::media_link(src)).mt(6.0));
        }
        card
    }

    /// One active subtitle cue as an overlay inside the media frame, styled by
    /// its inline spans and placed by WebVTT align/line/position/size settings.
    fn subtitle_cue(&self, id: &str, cue: &crate::SubtitleCue, single: bool) -> El {
        let mut spans: Vec<Span> = Vec::new();
        for span in &cue.spans {
            if span.range.start >= span.range.end
                || span.range.end > cue.text.len()
                || !cue.text.is_char_boundary(span.range.start)
                || !cue.text.is_char_boundary(span.range.end)
            {
                continue;
            }
            spans.push(match span.style {
                crate::SubtitleStyle::Bold => Span::new(span.range.start, span.range.end).weight(600.0),
                crate::SubtitleStyle::Italic => Span::new(span.range.start, span.range.end).italic(),
                crate::SubtitleStyle::Underline => {
                    Span::new(span.range.start, span.range.end).underline(self.theme.text)
                }
            });
        }
        let align = match cue.align {
            crate::SubtitleAlign::Left => rune::Align::Start,
            crate::SubtitleAlign::Center => rune::Align::Center,
            crate::SubtitleAlign::Right => rune::Align::End,
        };
        let line = rich(cue.text.clone(), spans).font(self.theme.body).color(self.theme.text).w_full().align(align);
        let key = if single {
            format!("media-subtitle:{}", id.rsplit_once(':').map_or(id, |(src, _)| src))
        } else {
            format!("media-subtitle:{id}")
        };
        let mut box_ = col().key(key).fill(self.theme.code_fill.alpha(0.85)).radius(3.0).px(6.0).py(2.0).child(line);
        let size = cue.size_percent.map(|percent| percent / 100.0);
        if cue.position_percent.is_none() && size.is_none() && cue.line_percent.is_none() {
            return box_.pin_frac(Some(0.0), None, Some(0.0), Some(0.06));
        }
        let size = size.unwrap_or(1.0).clamp(0.04, 1.0);
        let anchor = cue.position_percent.unwrap_or(match cue.align {
            crate::SubtitleAlign::Left => 0.0,
            crate::SubtitleAlign::Center => 50.0,
            crate::SubtitleAlign::Right => 100.0,
        }) / 100.0;
        let left = match cue.align {
            crate::SubtitleAlign::Left => anchor,
            crate::SubtitleAlign::Center => anchor - size / 2.0,
            crate::SubtitleAlign::Right => anchor - size,
        }
        .clamp(0.0, (1.0 - size).max(0.0));
        let right = (1.0 - left - size).max(0.0);
        let (top, bottom) = match cue.line_percent {
            None => (None, Some(0.06)),
            Some(percent) => {
                let fraction = (percent / 100.0).clamp(0.0, 1.0);
                if fraction <= 0.5 { (Some(fraction), None) } else { (None, Some((1.0 - fraction).max(0.0))) }
            }
        };
        box_ = box_.pin_frac(Some(left), top, Some(right), bottom);
        box_
    }

    /// The synthetic image block for an `<img>`/`<picture>`.
    fn image_block_from(&self, node: &HtmlNode) -> ImageBlock {
        ImageBlock {
            src: node_src(node).unwrap_or_default().to_owned(),
            alt: node.attr("alt").unwrap_or_default().to_owned(),
            title: node.attr("title").map(str::to_owned),
            srcset: node
                .srcset
                .iter()
                .map(|candidate| SrcSetCandidate {
                    url: candidate.url.clone(),
                    descriptor: candidate.descriptor.clone(),
                })
                .collect(),
            picture: Vec::new(),
            source: 0..0,
            line: 0,
        }
    }

    /// An [`Inline`] for an HTML subtree, so HTML prose shares the Markdown
    /// renderer's styles, links and selection.
    fn inline_from_node(&self, node: &HtmlNode) -> Inline {
        let mut inline = Inline::default();
        let mut stack = Vec::new();
        push_node(&mut inline, node, &mut stack);
        inline
    }
}

/// What the renderer does with a resolved media player's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaybackDecision {
    /// Draw the native Rune player.
    Play,
    /// Draw the placeholder card with its external-open chip.
    Fallback,
}

/// Pure decision from a player's state, so the success and failure branches
/// are testable without a `rune::Player`, a codec or GStreamer.
///
/// A missing player and `PlayerState::Failed` both fall back to the chip;
/// every other state draws the native player. `PlayerState` is
/// `#[non_exhaustive]`, so the last arm is a wildcard — a future state is
/// treated as playable, which keeps an existing player visible.
pub(crate) fn playback_decision(state: Option<rune::PlayerState>) -> PlaybackDecision {
    match state {
        None => PlaybackDecision::Fallback,
        Some(rune::PlayerState::Failed(_)) => PlaybackDecision::Fallback,
        Some(_) => PlaybackDecision::Play,
    }
}

/// The player's box: its natural size capped to the reading column while it
/// keeps its aspect ratio. An unknown size defaults to Rune's 16:9 at the full
/// column width, so an unloaded video still reserves a usable frame.
pub(crate) fn media_box(natural: Option<(u32, u32)>, column: f32) -> (f32, f32) {
    let column = column.max(1.0);
    match natural {
        Some((natural_w, natural_h)) if natural_w > 0 && natural_h > 0 => {
            let width = (natural_w as f32).min(column);
            (width, width * (natural_h as f32) / (natural_w as f32))
        }
        _ => (column, column * 9.0 / 16.0),
    }
}

fn is_block_tag(tag: HtmlTag) -> bool {
    matches!(
        tag,
        HtmlTag::Div
            | HtmlTag::P
            | HtmlTag::Figure
            | HtmlTag::Figcaption
            | HtmlTag::Details
            | HtmlTag::Table
            | HtmlTag::Ul
            | HtmlTag::Ol
            | HtmlTag::Blockquote
            | HtmlTag::Pre
            | HtmlTag::Img
            | HtmlTag::Picture
            | HtmlTag::Svg
            | HtmlTag::Video
            | HtmlTag::Audio
    )
}

/// Appends an HTML child to `inline`, with the style `stack` in effect.
fn push_node(inline: &mut Inline, node: &HtmlNode, stack: &mut Vec<InlineStyle>) {
    use HtmlTag::*;
    let start = inline.text.len();
    match node.tag {
        Br => {
            inline.text.push('\n');
            inline.objects.push(InlineObject {
                range: inline.text.len()..inline.text.len(),
                kind: InlineObjectKind::LineBreak,
                html: None,
            });
        }
        Img => {
            let start = inline.text.len();
            inline.text.push(lmdv_md::OBJECT_CHAR);
            inline.objects.push(InlineObject {
                range: start..inline.text.len(),
                kind: InlineObjectKind::Image,
                html: Some(node.clone()),
            });
        }
        Picture => {
            let start = inline.text.len();
            inline.text.push(lmdv_md::OBJECT_CHAR);
            inline.objects.push(InlineObject {
                range: start..inline.text.len(),
                kind: InlineObjectKind::Picture,
                html: Some(node.clone()),
            });
        }
        Video | Audio => {
            let start = inline.text.len();
            inline.text.push(lmdv_md::OBJECT_CHAR);
            inline.objects.push(InlineObject {
                range: start..inline.text.len(),
                kind: if node.tag == Video { InlineObjectKind::Video } else { InlineObjectKind::Audio },
                html: Some(node.clone()),
            });
        }
        Details => {
            let start = inline.text.len();
            inline.text.push(lmdv_md::OBJECT_CHAR);
            inline.objects.push(InlineObject {
                range: start..inline.text.len(),
                kind: InlineObjectKind::Details,
                html: Some(node.clone()),
            });
        }
        A => {
            for child in &node.children {
                push_child(inline, child, stack);
            }
            let end = inline.text.len();
            if end > start {
                let dest = node.attr("href").unwrap_or_default().to_owned();
                inline.spans.push(InlineSpan { range: start..end, style: InlineStyle::Link });
                inline.links.push(InlineLink { range: start..end, dest, title: node.attr("title").map(str::to_owned) });
            }
        }
        // L-12: an image map and its areas are metadata drawn by `html_image`;
        // inline they contribute no text.
        Map | Area => {}
        _ => {
            if let Some(style) = style_of(node.tag) {
                stack.push(style);
            }
            for child in &node.children {
                push_child(inline, child, stack);
            }
            if let Some(style) = style_of(node.tag) {
                stack.pop();
                let end = inline.text.len();
                if end > start {
                    inline.spans.push(InlineSpan { range: start..end, style });
                }
            }
        }
    }
}

fn push_child(inline: &mut Inline, child: &HtmlChild, stack: &[InlineStyle]) {
    match child {
        HtmlChild::Text(text) => push_text(inline, text),
        HtmlChild::Node(node) => {
            let mut stack = stack.to_vec();
            push_node(inline, node, &mut stack);
        }
    }
}

fn push_text(inline: &mut Inline, text: &str) {
    if !text.is_empty() {
        inline.text.push_str(text);
    }
}

fn style_of(tag: HtmlTag) -> Option<InlineStyle> {
    use HtmlTag::*;
    Some(match tag {
        Strong | B => InlineStyle::Strong,
        Em | I => InlineStyle::Em,
        Del | S => InlineStyle::Strike,
        Code => InlineStyle::Code,
        Mark => InlineStyle::Mark,
        Sub => InlineStyle::Sub,
        Sup => InlineStyle::Sup,
        Kbd => InlineStyle::Kbd,
        U | Ins => InlineStyle::Underline,
        _ => return None,
    })
}

fn flush_inline(renderer: &Renderer<'_>, pending: &mut Inline, blocks: &mut Vec<El>) {
    if pending.text.trim().is_empty() && pending.objects.is_empty() {
        *pending = Inline::default();
        return;
    }
    let inline = std::mem::take(pending);
    blocks.push(renderer.inline(&inline, InlineOptions::new(renderer.theme.body, renderer.theme.text)));
}

fn collect_rows<'a>(node: &'a HtmlNode, rows: &mut Vec<Vec<&'a HtmlNode>>) {
    match node.tag {
        HtmlTag::Tr => {
            let cells = node
                .children
                .iter()
                .filter_map(|child| match child {
                    HtmlChild::Node(cell) if matches!(cell.tag, HtmlTag::Td | HtmlTag::Th) => Some(cell),
                    _ => None,
                })
                .collect();
            rows.push(cells);
        }
        _ => {
            for child in &node.children {
                if let HtmlChild::Node(child) = child {
                    collect_rows(child, rows);
                }
            }
        }
    }
}

/// A stable hash of a subtree's tag, attributes and text, for state keys that
/// must survive a re-render but keep two sibling cards apart.
fn node_hash(node: &HtmlNode) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    fn walk(node: &HtmlNode, h: &mut std::collections::hash_map::DefaultHasher) {
        node.tag.name().hash(h);
        for (key, value) in &node.attrs {
            key.hash(h);
            value.hash(h);
        }
        for child in &node.children {
            match child {
                HtmlChild::Text(text) => text.hash(h),
                HtmlChild::Node(node) => walk(node, h),
            }
        }
    }
    walk(node, &mut h);
    h.finish()
}

/// An element's source: `src`, or the first `srcset` candidate when it has no
/// `src` (as `<source>` usually is).
fn node_src(node: &HtmlNode) -> Option<&str> {
    node.attr("src").filter(|src| !src.is_empty()).or_else(|| node.srcset.first().map(|c| c.url.as_str()))
}

/// The `<track>` children a [`crate::MediaResolver`] may load: only absent,
/// `subtitles` and `captions` kinds with a non-empty source survive. Other
/// kinds (descriptions, chapters, metadata) are not subtitles and their
/// sources are never forwarded.
/// A short, safe label for a subtitle track chip: its label, language or src.
fn media_track_label(track: &crate::SubtitleTrack) -> String {
    let label = track.label.trim();
    if !label.is_empty() {
        return label.to_owned();
    }
    let language = track.language.trim();
    if !language.is_empty() {
        return language.to_owned();
    }
    track.src.clone()
}

fn subtitle_tracks(node: &HtmlNode) -> Vec<crate::SubtitleTrack> {
    node.children
        .iter()
        .filter_map(|child| {
            let HtmlChild::Node(track) = child else { return None };
            if track.tag != HtmlTag::Track {
                return None;
            }
            let kind = track.attr("kind").unwrap_or_default().trim();
            if !(kind.is_empty() || kind.eq_ignore_ascii_case("subtitles") || kind.eq_ignore_ascii_case("captions")) {
                return None;
            }
            let src = track.attr("src")?;
            if src.is_empty() {
                return None;
            }
            Some(crate::SubtitleTrack {
                src: src.to_owned(),
                kind: kind.to_ascii_lowercase(),
                language: track.attr("srclang").unwrap_or_default().to_owned(),
                label: track.attr("label").unwrap_or_default().to_owned(),
                default: track.attr("default").is_some(),
            })
        })
        .collect()
}

fn html_align(attr: Option<&str>) -> Align {
    match attr.map(str::to_ascii_lowercase).as_deref() {
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        _ => Align::None,
    }
}

/// Every `<map>` in a fragment, in document order (L-12).
fn collect_maps(node: &HtmlNode, maps: &mut Vec<HtmlNode>) {
    if node.tag == HtmlTag::Map {
        maps.push(node.clone());
    }
    for child in &node.children {
        if let HtmlChild::Node(child) = child {
            collect_maps(child, maps);
        }
    }
}

/// Marker the parser writes on SVG shape and definition nodes. lmdv-md keeps
/// the name internal so it cannot collide with an HTML attribute in the safe
/// subset.
const SVG_SHAPE_ATTR: &str = "data-lmdv-shape";
/// Recursion, expansion and definition bounds so malformed or hostile SVG
/// cannot hang or exhaust memory.
const MAX_SVG_DEPTH: usize = 16;
const MAX_SVG_USES: usize = 64;
const MAX_SVG_NODES: usize = 16_384;
const MAX_SVG_DEFS: usize = 1024;
const MAX_SVG_GRADIENT_ATTRS: usize = 8;
const MAX_SVG_GRADIENT_STOPS: usize = 64;
const MAX_SVG_CSS_BYTES: usize = 8192;
const MAX_SVG_CSS_RULES: usize = 64;
const MAX_SVG_CSS_RULE_DECLARATIONS: usize = 32;
const MAX_SVG_CSS_DECLARATIONS: usize = 256;
const MAX_SVG_CSS_VALUE_LEN: usize = 128;
const MAX_GRADIENT_STROKE_SEGMENTS: usize = 1024;
const MAX_GRADIENT_STROKE_TRIANGLES: usize = 4096;
const MAX_SVG_GRADIENT_STROKE_TRIANGLES_TOTAL: usize = 16_384;
const MAX_GRADIENT_STROKE_SUBDIVISION_DEPTH: usize = 5;
const MAX_SVG_STROKE_POINTS: usize = 8192;

/// The drawn size of an `<svg>`: its `width`/`height`, or the viewBox size, or
/// SVG's 300×150 default, all bounded so a document cannot reserve a huge box.
fn svg_size(node: &HtmlNode) -> [f32; 2] {
    let view = svg_view_box(node.attr("viewbox"));
    let width = svg_dimension(node.attr("width"), view.map(|box_| box_[2]).unwrap_or(300.0));
    let height = svg_dimension(node.attr("height"), view.map(|box_| box_[3]).unwrap_or(150.0));
    [width.clamp(1.0, 4096.0), height.clamp(1.0, 4096.0)]
}

fn svg_dimension(value: Option<&str>, default: f32) -> f32 {
    value
        .and_then(|value| value.trim().trim_end_matches("px").parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(default)
}

fn svg_view_box(value: Option<&str>) -> Option<[f32; 4]> {
    let numbers = svg_numbers(value?, 4)?;
    let box_: [f32; 4] = numbers.try_into().ok()?;
    (box_[2] > 0.0 && box_[3] > 0.0).then_some(box_)
}

fn svg_numbers(value: &str, cap: usize) -> Option<Vec<f32>> {
    let mut out = Vec::new();
    for part in value.split(|ch: char| ch == ',' || ch.is_whitespace()) {
        if part.is_empty() {
            continue;
        }
        let Ok(number) = part.parse::<f32>() else { continue };
        if !number.is_finite() {
            continue;
        }
        out.push(number.clamp(-65535.0, 65535.0));
        if out.len() == cap {
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A coordinate may be negative; a length may not.
fn svg_value(value: Option<&str>, default: f32) -> f32 {
    value
        .and_then(|value| value.trim().trim_end_matches("px").parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(-65535.0, 65535.0))
        .unwrap_or(default)
}

fn svg_num(node: &HtmlNode, name: &str, default: f32) -> f32 {
    svg_value(node.attr(name), default).max(0.0)
}

fn svg_coord(node: &HtmlNode, name: &str, default: f32) -> f32 {
    svg_value(node.attr(name), default)
}

/// Build every supported shape in an SVG subtree, in document order.
pub(crate) fn svg_shape(node: &HtmlNode, text: Color) -> Shape {
    let mut shape = Shape::new();
    if let Some(box_) = svg_view_box(node.attr("viewbox")) {
        shape = shape.view_box(box_[2], box_[3]);
    }
    let defs = SvgDefs::collect(node);
    let css = SvgCss::collect(node);
    let mut dom_styles = HashMap::new();
    collect_dom_styles(node, &css, text, &mut dom_styles);
    let viewport = svg_viewport(node);
    let mut renderer = SvgRenderer {
        defs,
        css,
        dom_styles,
        viewport,
        stroke_triangles_left: MAX_SVG_GRADIENT_STROKE_TRIANGLES_TOTAL,
        uses_left: MAX_SVG_USES,
        nodes_left: MAX_SVG_NODES,
        active_uses: Vec::new(),
    };
    let defaults = SvgInherited::defaults(text);
    renderer.draw_node(node, SvgMatrix::IDENTITY, &defaults, &mut shape, 0);
    shape
}

/// The coordinate box of the `<svg>` viewport for percentage gradient
/// coordinates: the viewBox size when present, else the declared pixel size.
fn svg_viewport(node: &HtmlNode) -> [f32; 2] {
    if let Some(box_) = svg_view_box(node.attr("viewbox")) {
        return [box_[2], box_[3]];
    }
    svg_size(node)
}

/// Definitions addressable by local `#id` inside one SVG subtree.
struct SvgDefs<'a> {
    by_id: HashMap<&'a str, &'a HtmlNode>,
}

impl<'a> SvgDefs<'a> {
    fn collect(root: &'a HtmlNode) -> Self {
        let mut by_id = HashMap::new();
        collect_svg_ids(root, &mut by_id);
        Self { by_id }
    }

    fn lookup(&self, id: &str) -> Option<&'a HtmlNode> {
        let id = id.trim().trim_start_matches('#');
        if id.is_empty() {
            return None;
        }
        self.by_id.get(id).copied()
    }

    fn lookup_href(&self, href: &str) -> Option<&'a HtmlNode> {
        self.lookup(href.strip_prefix('#')?)
    }
}

fn collect_svg_ids<'a>(root: &'a HtmlNode, map: &mut HashMap<&'a str, &'a HtmlNode>) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if map.len() >= MAX_SVG_DEFS {
            break;
        }
        if node.attr(SVG_SHAPE_ATTR).is_some()
            && let Some(id) = node.attr("id").map(str::trim).filter(|id| !id.is_empty())
            && !map.contains_key(id)
        {
            map.insert(id, node);
        }
        for child in node.children.iter().rev() {
            if let HtmlChild::Node(child) = child {
                stack.push(child);
            }
        }
    }
}

/// Presentation properties resolved from presentation attributes, matching
/// stylesheet rules and inline `style` declarations, with SVG inheritance.
#[derive(Clone)]
struct SvgInherited {
    color: Color,
    fill: String,
    stroke: String,
    stroke_width: f32,
    fill_opacity: f32,
    stroke_opacity: f32,
    fill_rule: FillRule,
    cap: LineCap,
    join: LineJoin,
    miter_limit: f32,
    dashes: Vec<f32>,
    dash_offset: f32,
    stop_color: String,
    stop_opacity: f32,
}

impl SvgInherited {
    fn defaults(text: Color) -> Self {
        Self {
            color: text,
            fill: "black".to_owned(),
            stroke: "none".to_owned(),
            stroke_width: 1.0,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            fill_rule: FillRule::NonZero,
            cap: LineCap::Round,
            join: LineJoin::Round,
            miter_limit: 4.0,
            dashes: Vec::new(),
            dash_offset: 0.0,
            stop_color: "black".to_owned(),
            stop_opacity: 1.0,
        }
    }
}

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

#[derive(Clone, Debug, Default)]
struct SvgCss {
    rules: Vec<SvgCssRule>,
}

#[derive(Clone, Debug)]
struct SvgCssRule {
    selectors: Vec<SvgCssSelector>,
    declarations: Vec<(String, String)>,
    order: usize,
}

#[derive(Clone, Debug)]
struct SvgCssSelector {
    tag: Option<String>,
    ids: Vec<String>,
    classes: Vec<String>,
    specificity: (u8, u8, u8),
}

impl SvgCss {
    fn collect(root: &HtmlNode) -> Self {
        let mut text = String::new();
        collect_svg_style_text(root, &mut text);
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        if text.len() > MAX_SVG_CSS_BYTES || css_text_forbidden(text) {
            return Self::default();
        }
        let mut rules = Vec::new();
        let mut rest = text.trim();
        let mut selectors_total = 0usize;
        let mut declarations_total = 0usize;
        while !rest.is_empty() && rules.len() < MAX_SVG_CSS_RULES {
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
            let selectors = parse_css_selectors(selector_raw, remaining_selectors);
            if selectors.is_empty() {
                continue;
            }
            selectors_total += selectors.len();
            let remaining_declarations =
                MAX_SVG_CSS_DECLARATIONS.saturating_sub(declarations_total).min(MAX_SVG_CSS_RULE_DECLARATIONS);
            if remaining_declarations == 0 {
                break;
            }
            let declarations = parse_css_declarations(body, remaining_declarations);
            if declarations.is_empty() {
                continue;
            }
            declarations_total += declarations.len();
            let order = rules.len();
            rules.push(SvgCssRule { selectors, declarations, order });
        }
        Self { rules }
    }

    /// The cascaded property declarations for one SVG element: presentation
    /// attributes first, then matching rules by specificity/source order, then
    /// the inline `style` attribute.
    fn spec_for(&self, node: &HtmlNode) -> Vec<(String, String)> {
        let mut props: Vec<(String, String)> = Vec::new();
        for (name, value) in &node.attrs {
            let name = name.to_ascii_lowercase();
            if name == "style" || !SVG_CSS_PROPERTIES.contains(&name.as_str()) {
                continue;
            }
            let value = value.trim();
            if !value.is_empty() && css_value_valid(&name, value) {
                set_css_prop(&mut props, &name, value);
            }
        }
        let tag = svg_element_name(node);
        let id = node.attr("id");
        let classes: Vec<&str> = node.attr("class").map(|class| class.split_whitespace().collect()).unwrap_or_default();
        let mut matching: Vec<((u8, u8, u8), usize, usize)> = Vec::new();
        for (index, rule) in self.rules.iter().enumerate() {
            let mut best: Option<(u8, u8, u8)> = None;
            for selector in &rule.selectors {
                if selector_matches(selector, tag, id, &classes) {
                    best = Some(best.map_or(selector.specificity, |current| current.max(selector.specificity)));
                }
            }
            if let Some(specificity) = best {
                matching.push((specificity, rule.order, index));
            }
        }
        matching.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, _, index) in matching {
            for (name, value) in &self.rules[index].declarations {
                set_css_prop(&mut props, name, value);
            }
        }
        if let Some(style) = node.attr("style") {
            for (name, value) in parse_css_declarations(style, MAX_SVG_CSS_RULE_DECLARATIONS) {
                set_css_prop(&mut props, &name, &value);
            }
        }
        props
    }
}

fn set_css_prop(props: &mut Vec<(String, String)>, name: &str, value: &str) {
    if let Some(existing) = props.iter_mut().find(|(key, _)| key == name) {
        existing.1 = value.to_owned();
    } else {
        props.push((name.to_owned(), value.to_owned()));
    }
}

fn collect_svg_style_text(node: &HtmlNode, out: &mut String) {
    if out.len() >= MAX_SVG_CSS_BYTES {
        return;
    }
    if node.attr(SVG_SHAPE_ATTR) == Some("style") {
        for child in &node.children {
            if let HtmlChild::Text(text) = child {
                let remaining = MAX_SVG_CSS_BYTES.saturating_sub(out.len());
                let end = text.len().min(remaining);
                if let Some(slice) = text.get(..end) {
                    out.push_str(slice);
                }
                out.push('\n');
            }
        }
    }
    for child in &node.children {
        if let HtmlChild::Node(child) = child {
            collect_svg_style_text(child, out);
        }
    }
}

fn css_text_forbidden(text: &str) -> bool {
    text.contains('\\')
        || text.contains('@')
        || text.contains("/*")
        || text.contains("*/")
        || text.contains('<')
        || text.contains('>')
        || text.contains('!')
        || text.chars().any(|ch| ch.is_control() && !ch.is_whitespace())
}

fn css_value_forbidden(value: &str) -> bool {
    if css_text_forbidden(value) {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    ["expression", "javascript", "vbscript", "data:", "behavior", "-moz-binding"]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn css_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'-')
}

fn css_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn css_number_ok(value: &str, allow_percent: bool) -> bool {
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

fn css_dasharray_ok(value: &str) -> bool {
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

fn css_paint_ok(value: &str) -> bool {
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

fn css_value_valid(name: &str, raw: &str) -> bool {
    let value = raw.trim();
    if value.is_empty() || value.len() > MAX_SVG_CSS_VALUE_LEN || css_value_forbidden(value) {
        return false;
    }
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = collapsed.to_ascii_lowercase();
    match name {
        "fill" | "stroke" | "stop-color" | "color" => css_paint_ok(&collapsed),
        "stroke-width" | "stroke-dashoffset" | "stroke-miterlimit" => css_number_ok(&collapsed, false),
        "opacity" | "fill-opacity" | "stroke-opacity" | "stop-opacity" => css_number_ok(&collapsed, true),
        "stroke-dasharray" => css_dasharray_ok(&collapsed),
        "stroke-linecap" => matches!(lower.as_str(), "butt" | "round" | "square" | "inherit"),
        "stroke-linejoin" => matches!(lower.as_str(), "miter" | "round" | "bevel" | "inherit"),
        "fill-rule" => matches!(lower.as_str(), "nonzero" | "evenodd" | "inherit"),
        _ => false,
    }
}

fn parse_css_selectors(raw: &str, limit: usize) -> Vec<SvgCssSelector> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        if out.len() >= limit {
            break;
        }
        if let Some(selector) = parse_css_selector(part.trim()) {
            out.push(selector);
        }
    }
    out
}

fn parse_css_selector(selector: &str) -> Option<SvgCssSelector> {
    if selector.is_empty() || selector.len() > 128 || selector.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return None;
    }
    let bytes = selector.as_bytes();
    let &first = bytes.first()?;
    let mut index = 0usize;
    let mut parts = 0usize;
    let mut tag: Option<String> = None;
    if first == b'*' {
        index = 1;
        parts = 1;
    } else if first.is_ascii_alphabetic() {
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'-' | b'_')) {
            index += 1;
        }
        if index - start > 32 {
            return None;
        }
        tag = Some(selector[start..index].to_ascii_lowercase());
        parts = 1;
    }
    let mut ids: Vec<String> = Vec::new();
    let mut classes: Vec<String> = Vec::new();
    while index < bytes.len() {
        let prefix = bytes[index];
        if !matches!(prefix, b'.' | b'#') {
            return None;
        }
        index += 1;
        let &start_byte = bytes.get(index)?;
        if !css_ident_start(start_byte) {
            return None;
        }
        let start = index;
        index += 1;
        while index < bytes.len() && css_ident_continue(bytes[index]) {
            index += 1;
        }
        if index - start > 64 {
            return None;
        }
        let ident = selector[start..index].to_owned();
        if prefix == b'#' {
            ids.push(ident);
        } else {
            classes.push(ident);
        }
        parts += 1;
        if parts > 8 {
            return None;
        }
    }
    let specificity = (ids.len().min(255) as u8, classes.len().min(255) as u8, u8::from(tag.is_some()));
    (parts > 0).then_some(SvgCssSelector { tag, ids, classes, specificity })
}

fn parse_css_declarations(raw: &str, max: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in raw.split(';') {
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
        let value = value.trim();
        if css_value_valid(&name, value) {
            out.push((name, value.to_owned()));
        }
    }
    out
}

fn svg_element_name(node: &HtmlNode) -> Option<&str> {
    if let Some(marker) = node.attr(SVG_SHAPE_ATTR) {
        return Some(marker);
    }
    match node.tag {
        HtmlTag::Svg => Some("svg"),
        HtmlTag::A => Some("a"),
        _ => None,
    }
}

fn selector_matches(selector: &SvgCssSelector, tag: Option<&str>, id: Option<&str>, classes: &[&str]) -> bool {
    if let Some(selector_tag) = &selector.tag {
        let Some(tag) = tag else { return false };
        if !selector_tag.eq_ignore_ascii_case(tag) {
            return false;
        }
    }
    for selector_id in &selector.ids {
        if !id.is_some_and(|id| id == selector_id) {
            return false;
        }
    }
    for selector_class in &selector.classes {
        if !classes.iter().any(|class| *class == selector_class) {
            return false;
        }
    }
    true
}

fn svg_css_number(value: &str, allow_percent: bool) -> Option<f32> {
    let value = value.trim();
    if value.is_empty() || value.len() > MAX_SVG_CSS_VALUE_LEN {
        return None;
    }
    let (number, percent) = match value.strip_suffix('%') {
        Some(number) => (number.trim(), true),
        None => (value.strip_suffix("px").unwrap_or(value).trim(), false),
    };
    if percent && !allow_percent {
        return None;
    }
    let number = number.parse::<f32>().ok().filter(|number| number.is_finite())?;
    Some(if percent { number / 100.0 } else { number })
}

fn resolve_svg_color(value: &str, parent: Color) -> Color {
    let value = value.trim();
    if value.eq_ignore_ascii_case("inherit") || value.eq_ignore_ascii_case("currentcolor") {
        return parent;
    }
    parse_svg_color(value, parent, parent).unwrap_or(parent)
}

fn apply_svg_spec(parent: &SvgInherited, spec: &[(String, String)]) -> (SvgInherited, f32) {
    let mut style = parent.clone();
    let mut opacity = 1.0f32;
    for (name, value) in spec {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let inherit = value.eq_ignore_ascii_case("inherit");
        match name.as_str() {
            "color" if !inherit => style.color = resolve_svg_color(value, style.color),
            "fill" if !inherit => style.fill = value.to_owned(),
            "stroke" if !inherit => style.stroke = value.to_owned(),
            "stroke-width" if !inherit => {
                if let Some(width) = svg_css_number(value, false) {
                    style.stroke_width = width.clamp(0.0, 128.0);
                }
            }
            "fill-opacity" if !inherit => {
                if let Some(alpha) = svg_css_number(value, true) {
                    style.fill_opacity = alpha.clamp(0.0, 1.0);
                }
            }
            "stroke-opacity" if !inherit => {
                if let Some(alpha) = svg_css_number(value, true) {
                    style.stroke_opacity = alpha.clamp(0.0, 1.0);
                }
            }
            "opacity" if !inherit => {
                if let Some(alpha) = svg_css_number(value, true) {
                    opacity = alpha.clamp(0.0, 1.0);
                }
            }
            "fill-rule" if !inherit => match value.to_ascii_lowercase().as_str() {
                "evenodd" => style.fill_rule = FillRule::EvenOdd,
                "nonzero" => style.fill_rule = FillRule::NonZero,
                _ => {}
            },
            "stroke-linecap" if !inherit => match value.to_ascii_lowercase().as_str() {
                "butt" => style.cap = LineCap::Butt,
                "round" => style.cap = LineCap::Round,
                "square" => style.cap = LineCap::Square,
                _ => {}
            },
            "stroke-linejoin" if !inherit => match value.to_ascii_lowercase().as_str() {
                "miter" => style.join = LineJoin::Miter,
                "round" => style.join = LineJoin::Round,
                "bevel" => style.join = LineJoin::Bevel,
                _ => {}
            },
            "stroke-miterlimit" if !inherit => {
                if let Some(limit) = svg_css_number(value, false) {
                    style.miter_limit = limit.clamp(1.0, 1024.0);
                }
            }
            "stroke-dasharray" if !inherit => {
                style.dashes = if value.eq_ignore_ascii_case("none") { Vec::new() } else { svg_dasharray(Some(value)) };
            }
            "stroke-dashoffset" if !inherit => {
                if let Some(offset) = svg_css_number(value, false) {
                    style.dash_offset = offset.clamp(-65535.0, 65535.0);
                }
            }
            "stop-color" if !inherit => style.stop_color = value.to_owned(),
            "stop-opacity" if !inherit => {
                if let Some(alpha) = svg_css_number(value, true) {
                    style.stop_opacity = alpha.clamp(0.0, 1.0);
                }
            }
            _ => {}
        }
    }
    (style, opacity)
}

fn svg_node_key(node: &HtmlNode) -> usize {
    node as *const HtmlNode as usize
}

fn collect_dom_styles(root: &HtmlNode, css: &SvgCss, text: Color, out: &mut HashMap<usize, SvgInherited>) {
    let mut budget = MAX_SVG_NODES;
    let defaults = SvgInherited::defaults(text);
    let mut stack: Vec<(&HtmlNode, SvgInherited)> = vec![(root, defaults)];
    while let Some((node, parent)) = stack.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        let spec = css.spec_for(node);
        let (style, _opacity) = apply_svg_spec(&parent, &spec);
        out.insert(svg_node_key(node), style.clone());
        for child in node.children.iter().rev() {
            if let HtmlChild::Node(child) = child {
                stack.push((child, style.clone()));
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum SvgGradientShape {
    Linear { start: [f32; 2], end: [f32; 2] },
    Radial { center: [f32; 2], radius: [f32; 2] },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SvgGradientUnits {
    ObjectBoundingBox,
    UserSpaceOnUse,
}

/// One resolved linear or radial gradient definition, ready to map onto a
/// shape's local (pre-transform) bounding box at paint time. Focal points
/// (`fx`/`fy`) are parsed and bounded by the parser but Rune's `Gradient` has
/// no focal offset, so the radial centre is used; `spreadMethod` likewise stays
/// pad (Rune clamps stops).
#[derive(Clone)]
struct SvgGradientDef {
    shape: SvgGradientShape,
    units: SvgGradientUnits,
    transform: SvgMatrix,
    stops: Vec<(f32, Color)>,
}

impl SvgGradientDef {
    /// Builds the Rune gradient in the shape's final coordinate space from its
    /// local (untransformed) bounding box and shape transform.
    fn to_gradient(&self, local_bbox: [f32; 4], matrix: SvgMatrix, opacity: f32) -> Option<Gradient> {
        if self.stops.is_empty() {
            return None;
        }
        let stops = self.stops.as_slice();
        let bbox_map =
            SvgMatrix { a: local_bbox[2], b: 0.0, c: 0.0, d: local_bbox[3], e: local_bbox[0], f: local_bbox[1] };
        let affine = match self.units {
            SvgGradientUnits::ObjectBoundingBox => {
                if local_bbox[2] <= 0.0 || local_bbox[3] <= 0.0 {
                    return None;
                }
                // gradientTransform acts in the unit bounding-box space, then
                // the bounding box maps to local coordinates, then the shape's
                // ancestor/element transform maps to final coordinates.
                matrix.compose(bbox_map.compose(self.transform))
            }
            SvgGradientUnits::UserSpaceOnUse => matrix.compose(self.transform),
        };
        let gradient = match self.shape {
            SvgGradientShape::Linear { start, end } => {
                let base = Gradient::linear(start, end, stops);
                if base.is_empty() {
                    return None;
                }
                base.transformed([affine.a, affine.b, affine.c, affine.d, affine.e, affine.f])
            }
            SvgGradientShape::Radial { center, radius } => {
                let base = radial_gradient_affine(center, radius[0], stops, affine)?;
                if base.is_empty() || base.stops().is_empty() {
                    return None;
                }
                return Some(base.with_alpha(opacity.clamp(0.0, 1.0)));
            }
        };
        if gradient.is_empty() || gradient.stops().is_empty() {
            return None;
        }
        Some(gradient.with_alpha(opacity.clamp(0.0, 1.0)))
    }
}

/// Applies an affine transform to a radial gradient exactly: the image of a
/// circle under a general affine map is an ellipse, which Rune represents as
/// `center` + `[rx, ry]` + clockwise `rotation`. Computing the ellipse from
/// the transform's 2x2 matrix avoids Rune's column-norm approximation on
/// rotated/skewed or object-bounding-box gradient transforms.
fn radial_gradient_affine(
    center: [f32; 2],
    radius: f32,
    stops: &[(f32, Color)],
    affine: SvgMatrix,
) -> Option<Gradient> {
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    let mapped_center = affine.apply(center);
    let m00 = affine.a * radius;
    let m01 = affine.c * radius;
    let m10 = affine.b * radius;
    let m11 = affine.d * radius;
    let e00 = m00 * m00 + m10 * m10;
    let e01 = m00 * m01 + m10 * m11;
    let e11 = m01 * m01 + m11 * m11;
    let trace = e00 + e11;
    let diff = e00 - e11;
    let disc = (diff * diff + 4.0 * e01 * e01).max(0.0).sqrt();
    let lambda1 = (trace + disc) * 0.5;
    let lambda2 = (trace - disc) * 0.5;
    if !lambda1.is_finite() || !lambda2.is_finite() || lambda1 <= 1e-12 || lambda2 <= 1e-12 {
        return None;
    }
    let sigma1 = lambda1.sqrt();
    let sigma2 = lambda2.sqrt();
    let theta = if disc <= 1e-9 { 0.0 } else { 0.5 * (2.0 * e01).atan2(diff) };
    let (sin_t, cos_t) = theta.sin_cos();
    let ux = m00 * cos_t + m01 * sin_t;
    let uy = m10 * cos_t + m11 * sin_t;
    let angle = uy.atan2(ux);
    if !mapped_center[0].is_finite() || !mapped_center[1].is_finite() || !angle.is_finite() {
        return None;
    }
    let base = Gradient::radial(mapped_center, [sigma1, sigma2], stops);
    if base.is_empty() {
        return None;
    }
    Some(base.rotated(angle, mapped_center))
}

/// Resolves one gradient element (following local `href` inheritance with a
/// cycle guard) into a drawable definition.
fn gradient_def(
    node: &HtmlNode,
    defs: &SvgDefs<'_>,
    current: Color,
    viewport: [f32; 2],
    css: &SvgCss,
    dom_styles: &HashMap<usize, SvgInherited>,
) -> Option<SvgGradientDef> {
    let mut chain: Vec<&HtmlNode> = Vec::new();
    let mut next = Some(node);
    while let Some(candidate) = next {
        if chain.len() >= MAX_SVG_GRADIENT_ATTRS || chain.iter().any(|seen| std::ptr::eq(*seen, candidate)) {
            break;
        }
        chain.push(candidate);
        next = candidate
            .attr("href")
            .and_then(|href| defs.lookup_href(href))
            .filter(|target| matches!(target.attr(SVG_SHAPE_ATTR), Some("lineargradient" | "radialgradient")));
    }
    let attr = |name: &str| chain.iter().find_map(|node| node.attr(name));
    let kind = node.attr(SVG_SHAPE_ATTR)?.to_ascii_lowercase();
    let units = if attr("gradientunits").is_some_and(|value| value.trim().eq_ignore_ascii_case("userspaceonuse")) {
        SvgGradientUnits::UserSpaceOnUse
    } else {
        SvgGradientUnits::ObjectBoundingBox
    };
    let transform = SvgMatrix::parse(attr("gradienttransform"));
    let stops_node = chain.iter().copied().find(|candidate| {
        candidate
            .children
            .iter()
            .any(|child| matches!(child, HtmlChild::Node(child) if child.attr(SVG_SHAPE_ATTR) == Some("stop")))
    });
    let stops = stops_node.map(|node| gradient_stops(node, current, css, dom_styles)).unwrap_or_default();
    if stops.is_empty() {
        return None;
    }
    let shape = match kind.as_str() {
        "lineargradient" => {
            let x1 = gradient_length(attr("x1"), 0.0, viewport[0], units);
            let y1 = gradient_length(attr("y1"), 0.0, viewport[1], units);
            let x2 = gradient_length(attr("x2"), 1.0, viewport[0], units);
            let y2 = gradient_length(attr("y2"), 0.0, viewport[1], units);
            SvgGradientShape::Linear { start: [x1, y1], end: [x2, y2] }
        }
        "radialgradient" => {
            let cx = gradient_length(attr("cx"), 0.5, viewport[0], units);
            let cy = gradient_length(attr("cy"), 0.5, viewport[1], units);
            let diagonal = ((viewport[0] * viewport[0] + viewport[1] * viewport[1]) / 2.0).sqrt();
            let r = gradient_length(attr("r"), 0.5, diagonal, units).max(0.0);
            if r <= 0.0 {
                return None;
            }
            SvgGradientShape::Radial { center: [cx, cy], radius: [r, r] }
        }
        _ => return None,
    };
    Some(SvgGradientDef { shape, units, transform, stops })
}

fn gradient_length(value: Option<&str>, default_fraction: f32, reference: f32, units: SvgGradientUnits) -> f32 {
    let reference = if units == SvgGradientUnits::ObjectBoundingBox { 1.0 } else { reference };
    let Some(raw) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return default_fraction * reference;
    };
    let (number, percent) = match raw.strip_suffix('%') {
        Some(number) => (number.trim().parse::<f32>(), true),
        None => (raw.trim_end_matches("px").parse::<f32>(), false),
    };
    let Ok(number) = number else { return default_fraction * reference };
    if !number.is_finite() {
        return default_fraction * reference;
    }
    let length = if percent { number / 100.0 * reference } else { number };
    length.clamp(-65535.0, 65535.0)
}

fn gradient_stops(
    node: &HtmlNode,
    current: Color,
    css: &SvgCss,
    dom_styles: &HashMap<usize, SvgInherited>,
) -> Vec<(f32, Color)> {
    let mut stops: Vec<(f32, Color)> = Vec::new();
    for child in &node.children {
        let HtmlChild::Node(child) = child else { continue };
        if child.attr(SVG_SHAPE_ATTR) != Some("stop") {
            continue;
        }
        if stops.len() >= MAX_SVG_GRADIENT_STOPS {
            break;
        }
        let offset = child
            .attr("offset")
            .map(str::trim)
            .and_then(|value| {
                let (number, percent) = match value.strip_suffix('%') {
                    Some(number) => (number.trim().parse::<f32>().ok()?, true),
                    None => (value.parse::<f32>().ok()?, false),
                };
                number.is_finite().then(|| if percent { number / 100.0 } else { number })
            })
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        let style = dom_styles.get(&svg_node_key(child)).cloned().unwrap_or_else(|| {
            let base = SvgInherited::defaults(current);
            let spec = css.spec_for(child);
            apply_svg_spec(&base, &spec).0
        });
        let color = parse_svg_color(&style.stop_color, Color::BLACK, style.color).unwrap_or(Color::BLACK);
        let opacity = style.stop_opacity.clamp(0.0, 1.0);
        stops.push((offset, color.alpha((color.a * opacity).clamp(0.0, 1.0))));
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    stops
}

/// The paint an SVG presentation attribute asks for after gradient lookup.
#[derive(Clone)]
enum SvgPaintSpec {
    None,
    Solid(Color),
    Gradient { def: SvgGradientDef, opacity: f32, fallback: Color },
}

enum SvgResolvedFill {
    None,
    Solid(Color),
    Gradient(Gradient),
}

struct SvgRenderer<'a> {
    defs: SvgDefs<'a>,
    css: SvgCss,
    dom_styles: HashMap<usize, SvgInherited>,
    viewport: [f32; 2],
    stroke_triangles_left: usize,
    uses_left: usize,
    nodes_left: usize,
    active_uses: Vec<&'a str>,
}

impl<'a> SvgRenderer<'a> {
    fn draw_children(
        &mut self,
        node: &'a HtmlNode,
        parent: SvgMatrix,
        parent_style: &SvgInherited,
        shape: &mut Shape,
        depth: usize,
    ) {
        for child in &node.children {
            if let HtmlChild::Node(child) = child {
                self.draw_node(child, parent, parent_style, shape, depth);
            }
        }
    }

    fn draw_node(
        &mut self,
        node: &'a HtmlNode,
        parent: SvgMatrix,
        parent_style: &SvgInherited,
        shape: &mut Shape,
        depth: usize,
    ) {
        if depth > MAX_SVG_DEPTH || self.nodes_left == 0 {
            return;
        }
        self.nodes_left -= 1;
        let matrix = parent.compose(SvgMatrix::parse(node.attr("transform")));
        let spec = self.css.spec_for(node);
        let (style, opacity) = apply_svg_spec(parent_style, &spec);
        let Some(name) = node.attr(SVG_SHAPE_ATTR) else {
            // An `<a>` or another container: its shapes still draw, and its
            // link runs stay in the text below the drawing for clicks (L-12).
            self.draw_children(node, matrix, &style, shape, depth + 1);
            return;
        };
        match name {
            // Definitions are resolved on demand and never painted directly.
            "defs" | "lineargradient" | "radialgradient" | "stop" | "symbol" | "style" => return,
            "g" => {
                self.draw_children(node, matrix, &style, shape, depth + 1);
                return;
            }
            "svg" => {
                let x = svg_coord(node, "x", 0.0);
                let y = svg_coord(node, "y", 0.0);
                let local = matrix.compose(SvgMatrix::translate(x, y));
                let content = local.compose(nested_svg_matrix(node, self.viewport));
                self.draw_children(node, content, &style, shape, depth + 1);
                return;
            }
            "use" => {
                self.draw_use(node, matrix, &style, shape, depth);
                return;
            }
            _ => {}
        }
        let fill_opacity = opacity * style.fill_opacity;
        let stroke_opacity = opacity * style.stroke_opacity;
        let fill = if matches!(name, "line" | "polyline") {
            SvgPaintSpec::None
        } else {
            self.parse_paint(Some(style.fill.as_str()), Color::BLACK, style.color, fill_opacity)
        };
        let stroke = self.parse_paint(Some(style.stroke.as_str()), Color::BLACK, style.color, stroke_opacity);
        let width = style.stroke_width;
        let cap = style.cap;
        let join = style.join;
        let mut stroke_style = StrokeStyle::new().with_cap(cap).with_join(join).with_miter_limit(style.miter_limit);
        if !style.dashes.is_empty() {
            stroke_style = stroke_style.with_dash_array(style.dashes.as_slice());
        }
        if style.dash_offset != 0.0 {
            stroke_style = stroke_style.with_dash_offset(style.dash_offset);
        }
        let styled_stroke = stroke_style.is_dashed() || join != LineJoin::Round;
        let rule = style.fill_rule;
        match name {
            "rect" => {
                let (x, y) = (svg_coord(node, "x", 0.0), svg_coord(node, "y", 0.0));
                let (w, h) = (svg_num(node, "width", 0.0), svg_num(node, "height", 0.0));
                if w <= 0.0 || h <= 0.0 {
                    return;
                }
                let local_bbox = [x, y, w, h];
                let corners = rect_points(x, y, w, h, matrix);
                let rx = svg_num(node, "rx", 0.0).min(w / 2.0);
                let ry = svg_num(node, "ry", rx).min(h / 2.0);
                match self.resolve_fill(&fill, local_bbox, matrix) {
                    SvgResolvedFill::None => {}
                    SvgResolvedFill::Solid(color) => {
                        *shape = if matrix.is_identity() {
                            if rx > 0.0 && ry > 0.0 {
                                shape.clone().rounded_rect_corners([x, y, w, h], [rx, ry, rx, ry], color)
                            } else {
                                // An axis-aligned box snaps to device pixels like a
                                // native fill, so thin bars and gaps stay crisp.
                                shape.clone().rect([x, y, w, h], color)
                            }
                        } else {
                            shape.clone().fill(corners.clone(), color)
                        };
                    }
                    SvgResolvedFill::Gradient(gradient) => {
                        *shape = if matrix.is_identity() {
                            if rx > 0.0 && ry > 0.0 {
                                shape.clone().rounded_rect_corners_gradient([x, y, w, h], [rx, ry, rx, ry], gradient)
                            } else {
                                shape.clone().rect_gradient([x, y, w, h], gradient)
                            }
                        } else {
                            shape.clone().fill_gradient(corners.clone(), gradient)
                        };
                    }
                }
                let stroke_paint = self.resolve_stroke_spec(&stroke, local_bbox, matrix);
                self.append_stroke(
                    shape,
                    &[SvgStrokeSubpath { points: corners, closed: true }],
                    width,
                    &stroke_style,
                    cap,
                    styled_stroke,
                    &stroke_paint,
                );
            }
            "circle" | "ellipse" => {
                let cx = svg_coord(node, "cx", 0.0);
                let cy = svg_coord(node, "cy", 0.0);
                let rx = svg_num(node, if name == "circle" { "r" } else { "rx" }, 0.0);
                let ry = if name == "circle" { rx } else { svg_num(node, "ry", rx) };
                if rx <= 0.0 || ry <= 0.0 {
                    return;
                }
                let local_bbox = [cx - rx, cy - ry, 2.0 * rx, 2.0 * ry];
                let points = ellipse_points(cx, cy, rx, ry, matrix);
                match self.resolve_fill(&fill, local_bbox, matrix) {
                    SvgResolvedFill::None => {}
                    SvgResolvedFill::Solid(color) => {
                        *shape = shape.clone().fill(points.clone(), color);
                    }
                    SvgResolvedFill::Gradient(gradient) => {
                        *shape = shape.clone().fill_gradient(points.clone(), gradient);
                    }
                }
                let stroke_paint = self.resolve_stroke_spec(&stroke, local_bbox, matrix);
                self.append_stroke(
                    shape,
                    &[SvgStrokeSubpath { points, closed: true }],
                    width,
                    &stroke_style,
                    cap,
                    styled_stroke,
                    &stroke_paint,
                );
            }
            "line" => {
                let a_local = [svg_coord(node, "x1", 0.0), svg_coord(node, "y1", 0.0)];
                let b_local = [svg_coord(node, "x2", 0.0), svg_coord(node, "y2", 0.0)];
                let a = matrix.apply(a_local);
                let b = matrix.apply(b_local);
                let local_bbox = svg_points_bounds(&[a_local, b_local]).unwrap_or([a_local[0], a_local[1], 0.0, 0.0]);
                let stroke_paint = self.resolve_stroke_spec(&stroke, local_bbox, matrix);
                self.append_stroke(
                    shape,
                    &[SvgStrokeSubpath { points: vec![a, b], closed: false }],
                    width,
                    &stroke_style,
                    cap,
                    styled_stroke,
                    &stroke_paint,
                );
            }
            "polyline" | "polygon" => {
                let Some(numbers) = svg_numbers(node.attr("points").unwrap_or_default(), 4096) else { return };
                let local_points: Vec<[f32; 2]> =
                    numbers.as_chunks::<2>().0.iter().map(|pair| [pair[0], pair[1]]).collect();
                if local_points.len() < 2 {
                    return;
                }
                let local_bbox = svg_points_bounds(&local_points).unwrap_or([0.0, 0.0, 0.0, 0.0]);
                let points: Vec<[f32; 2]> = local_points.iter().map(|point| matrix.apply(*point)).collect();
                if name == "polygon" {
                    match self.resolve_fill(&fill, local_bbox, matrix) {
                        SvgResolvedFill::None => {}
                        SvgResolvedFill::Solid(color) => {
                            *shape = shape.clone().fill(points.clone(), color);
                        }
                        SvgResolvedFill::Gradient(gradient) => {
                            *shape = shape.clone().fill_gradient(points.clone(), gradient);
                        }
                    }
                }
                let stroke_paint = self.resolve_stroke_spec(&stroke, local_bbox, matrix);
                self.append_stroke(
                    shape,
                    &[SvgStrokeSubpath { points, closed: name == "polygon" }],
                    width,
                    &stroke_style,
                    cap,
                    styled_stroke,
                    &stroke_paint,
                );
            }
            "path" => {
                let d = node.attr("d").unwrap_or_default();
                let local_path = Path::from_svg(d);
                let local_bbox = local_path.bounds().unwrap_or([0.0, 0.0, 0.0, 0.0]);
                let path = if matrix.is_identity() {
                    local_path
                } else {
                    let mut sink = TransformedPath::new(matrix);
                    parse_svg_path(d, &mut sink);
                    sink.path
                };
                match self.resolve_fill(&fill, local_bbox, matrix) {
                    SvgResolvedFill::None => {}
                    SvgResolvedFill::Solid(color) => {
                        *shape = shape.clone().fill_path_with(&path, rule, color);
                    }
                    SvgResolvedFill::Gradient(gradient) => {
                        *shape = shape.clone().fill_path_gradient_with(&path, rule, gradient);
                    }
                }
                let stroke_paint = self.resolve_stroke_spec(&stroke, local_bbox, matrix);
                match stroke_paint {
                    SvgStrokePaint::None => {}
                    SvgStrokePaint::Solid(color) => {
                        append_path_solid(shape, &path, width, &stroke_style, cap, styled_stroke, color);
                    }
                    SvgStrokePaint::Gradient(gradient) => {
                        let mut sink = SvgStrokeSink::new(matrix);
                        parse_svg_path(d, &mut sink);
                        let (subpaths, overflow) = sink.finish();
                        let ok =
                            !overflow && self.append_gradient_stroke(shape, &subpaths, width, &stroke_style, &gradient);
                        if !ok {
                            let midpoint = gradient.sample(0.5);
                            append_path_solid(shape, &path, width, &stroke_style, cap, styled_stroke, midpoint);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn draw_use(
        &mut self,
        node: &'a HtmlNode,
        matrix: SvgMatrix,
        style: &SvgInherited,
        shape: &mut Shape,
        depth: usize,
    ) {
        if self.uses_left == 0 {
            return;
        }
        let Some(href) = node.attr("href") else { return };
        let Some(id) = href.trim().strip_prefix('#') else { return };
        if id.is_empty() || self.active_uses.contains(&id) {
            return;
        }
        let Some(target) = self.defs.lookup(id) else { return };
        self.uses_left -= 1;
        let x = svg_coord(node, "x", 0.0);
        let y = svg_coord(node, "y", 0.0);
        let local = matrix.compose(SvgMatrix::translate(x, y));
        self.active_uses.push(id);
        if matches!(target.attr(SVG_SHAPE_ATTR), Some("symbol" | "svg")) {
            let view_box = svg_view_box(target.attr("viewbox"));
            let width = svg_use_dimension(node.attr("width"), target.attr("width"), self.viewport[0]);
            let height = svg_use_dimension(node.attr("height"), target.attr("height"), self.viewport[1]);
            let map = svg_viewport_matrix(view_box, width, height, target.attr("preserveaspectratio"));
            let target_matrix = local.compose(map).compose(SvgMatrix::parse(target.attr("transform")));
            let target_spec = self.css.spec_for(target);
            let (target_style, _) = apply_svg_spec(style, &target_spec);
            self.draw_children(target, target_matrix, &target_style, shape, depth + 1);
        } else {
            self.draw_node(target, local, style, shape, depth + 1);
        }
        self.active_uses.pop();
    }

    fn parse_paint(&self, attr: Option<&str>, fallback: Color, current: Color, opacity: f32) -> SvgPaintSpec {
        let Some(raw) = attr else { return SvgPaintSpec::None };
        let value = raw.trim();
        if value.is_empty() || value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("transparent") {
            return SvgPaintSpec::None;
        }
        let lower = value.to_ascii_lowercase();
        if lower.starts_with("url(") {
            let open = 4usize;
            let close = value[open..].find(')').map(|offset| open + offset).unwrap_or(value.len());
            let inner = value[open..close].trim().trim_matches(|ch| ch == '"' || ch == '\'');
            let after = value.get(close + 1..).map(str::trim).unwrap_or("");
            let current_fallback = current.alpha((current.a * opacity.clamp(0.0, 1.0)).min(1.0));
            let fallback_solid = if after.is_empty() {
                current_fallback
            } else if after.eq_ignore_ascii_case("none") || after.eq_ignore_ascii_case("transparent") {
                return SvgPaintSpec::None;
            } else {
                svg_paint(Some(after), current, current, opacity).unwrap_or(current_fallback)
            };
            if let Some(id) = inner.strip_prefix('#')
                && !id.is_empty()
                && id.len() <= 128
                && let Some(target) = self.defs.lookup(id)
                && matches!(target.attr(SVG_SHAPE_ATTR), Some("lineargradient" | "radialgradient"))
                && let Some(def) = gradient_def(target, &self.defs, current, self.viewport, &self.css, &self.dom_styles)
            {
                return SvgPaintSpec::Gradient { def, opacity: opacity.clamp(0.0, 1.0), fallback: fallback_solid };
            }
            // Missing, external or unsupported paint servers fall back to a
            // solid colour: the optional trailing colour, else currentColor.
            return SvgPaintSpec::Solid(fallback_solid);
        }
        match svg_paint(Some(value), fallback, current, opacity) {
            Some(color) => SvgPaintSpec::Solid(color),
            None => SvgPaintSpec::None,
        }
    }

    fn resolve_fill(&self, spec: &SvgPaintSpec, local_bbox: [f32; 4], matrix: SvgMatrix) -> SvgResolvedFill {
        match spec {
            SvgPaintSpec::None => SvgResolvedFill::None,
            SvgPaintSpec::Solid(color) => SvgResolvedFill::Solid(*color),
            SvgPaintSpec::Gradient { def, opacity, fallback } => match def.to_gradient(local_bbox, matrix, *opacity) {
                Some(gradient) => SvgResolvedFill::Gradient(gradient),
                None => SvgResolvedFill::Solid(*fallback),
            },
        }
    }

    fn resolve_stroke_spec(&self, spec: &SvgPaintSpec, local_bbox: [f32; 4], matrix: SvgMatrix) -> SvgStrokePaint {
        match spec {
            SvgPaintSpec::None => SvgStrokePaint::None,
            SvgPaintSpec::Solid(color) => SvgStrokePaint::Solid(*color),
            SvgPaintSpec::Gradient { def, opacity, fallback } => match def.to_gradient(local_bbox, matrix, *opacity) {
                Some(gradient) => SvgStrokePaint::Gradient(gradient),
                None => SvgStrokePaint::Solid(*fallback),
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn append_stroke(
        &mut self,
        shape: &mut Shape,
        subpaths: &[SvgStrokeSubpath],
        width: f32,
        style: &StrokeStyle,
        cap: LineCap,
        styled: bool,
        paint: &SvgStrokePaint,
    ) {
        match paint {
            SvgStrokePaint::None => {}
            SvgStrokePaint::Solid(color) => {
                append_solid_stroke(shape, subpaths, width, style, cap, styled, *color);
            }
            SvgStrokePaint::Gradient(gradient) => {
                if !self.append_gradient_stroke(shape, subpaths, width, style, gradient) {
                    let midpoint = gradient.sample(0.5);
                    append_solid_stroke(shape, subpaths, width, style, cap, styled, midpoint);
                }
            }
        }
    }

    /// Paints a gradient stroke as sampled triangles along the stroked
    /// geometry. Rune's `expand_stroke` supplies the exact caps/joins/dashes
    /// mesh; each triangle is coloured by the gradient at its centroid. Returns
    /// `false` on overflow or an empty expansion so the caller can fall back to
    /// the midpoint solid stroke.
    fn append_gradient_stroke(
        &mut self,
        shape: &mut Shape,
        subpaths: &[SvgStrokeSubpath],
        width: f32,
        style: &StrokeStyle,
        gradient: &Gradient,
    ) -> bool {
        if width <= 0.0 || width > 65_536.0 || subpaths.is_empty() || self.stroke_triangles_left == 0 {
            return false;
        }
        let max_triangles = MAX_GRADIENT_STROKE_TRIANGLES.min(self.stroke_triangles_left);
        let mut total_length = 0.0f64;
        let mut segment_count = 0usize;
        let mut has_geometry = false;
        for sub in subpaths {
            if sub.points.len() < 2 {
                continue;
            }
            let length = subpath_length(&sub.points, sub.closed);
            if !length.is_finite() || length <= 1e-6 {
                continue;
            }
            has_geometry = true;
            let count = sub.points.len().saturating_sub(1) + usize::from(sub.closed);
            segment_count = segment_count.saturating_add(count);
            total_length += length;
        }
        if !has_geometry
            || segment_count == 0
            || segment_count > MAX_GRADIENT_STROKE_SEGMENTS
            || !total_length.is_finite()
            || total_length <= 0.0
        {
            return false;
        }
        let spacing = ((total_length / 48.0) as f32).max(1e-4);
        let mut remaining = MAX_GRADIENT_STROKE_SEGMENTS.saturating_sub(segment_count);
        let mut triangle_points: Vec<[f32; 2]> = Vec::new();
        let mut triangle_colors: Vec<Color> = Vec::new();
        let mut tri_count = 0usize;
        for sub in subpaths {
            if sub.points.len() < 2 {
                continue;
            }
            let length = subpath_length(&sub.points, sub.closed);
            if !length.is_finite() || length <= 1e-6 {
                continue;
            }
            let Some(points) = subdivide_stroke(&sub.points, sub.closed, spacing, &mut remaining) else {
                return false;
            };
            let (verts, tris) = expand_stroke(&points, sub.closed, width, style);
            if verts.is_empty() || tris.is_empty() {
                return false;
            }
            if tri_count.saturating_add(tris.len()) > max_triangles {
                return false;
            }
            for (indices, _) in tris {
                let Some(&a) = verts.get(indices[0]) else { return false };
                let Some(&b) = verts.get(indices[1]) else { return false };
                let Some(&c) = verts.get(indices[2]) else { return false };
                if !emit_gradient_triangle(
                    gradient,
                    a,
                    b,
                    c,
                    0,
                    max_triangles,
                    &mut tri_count,
                    &mut triangle_points,
                    &mut triangle_colors,
                ) {
                    return false;
                }
            }
        }
        if triangle_points.is_empty() {
            return false;
        }
        self.stroke_triangles_left = self.stroke_triangles_left.saturating_sub(triangle_colors.len());
        *shape = shape.clone().triangles(triangle_points, triangle_colors);
        true
    }
}

#[derive(Clone)]
enum SvgStrokePaint {
    None,
    Solid(Color),
    Gradient(Gradient),
}

struct SvgStrokeSubpath {
    points: Vec<[f32; 2]>,
    closed: bool,
}

fn append_solid_stroke(
    shape: &mut Shape,
    subpaths: &[SvgStrokeSubpath],
    width: f32,
    style: &StrokeStyle,
    cap: LineCap,
    styled: bool,
    color: Color,
) {
    if width <= 0.0 {
        return;
    }
    for sub in subpaths {
        if sub.points.len() < 2 {
            continue;
        }
        *shape = if styled {
            shape.clone().stroke_styled(sub.points.clone(), sub.closed, width, style.clone(), color)
        } else {
            shape.clone().stroke_with(sub.points.clone(), sub.closed, width, cap, color)
        };
    }
}

fn append_path_solid(
    shape: &mut Shape,
    path: &Path,
    width: f32,
    style: &StrokeStyle,
    cap: LineCap,
    styled: bool,
    color: Color,
) {
    if width <= 0.0 {
        return;
    }
    *shape = if styled {
        shape.clone().stroke_path_styled(path, width, style, color)
    } else {
        shape.clone().stroke_path(path, width, cap, color)
    };
}

fn point_distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    (dx * dx + dy * dy).sqrt()
}

fn subpath_length(points: &[[f32; 2]], closed: bool) -> f64 {
    let mut total = 0.0f64;
    for window in points.windows(2) {
        total += f64::from(point_distance(window[0], window[1]));
    }
    if closed && points.len() > 2 {
        total += f64::from(point_distance(points[points.len() - 1], points[0]));
    }
    total
}

fn subdivide_stroke(points: &[[f32; 2]], closed: bool, spacing: f32, remaining: &mut usize) -> Option<Vec<[f32; 2]>> {
    let n = points.len();
    if n < 2 {
        return None;
    }
    let edge_count = if closed { n } else { n - 1 };
    let mut out = Vec::with_capacity(n + 16);
    out.push(points[0]);
    for index in 0..edge_count {
        let a = points[index];
        let b = points[(index + 1) % n];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let length = (dx * dx + dy * dy).sqrt();
        let pieces = if length.is_finite() && spacing > 0.0 { ((length / spacing).ceil() as usize).max(1) } else { 1 };
        let extra = pieces.saturating_sub(1);
        if extra > *remaining {
            return None;
        }
        *remaining -= extra;
        for step in 1..pieces {
            let t = step as f32 / pieces as f32;
            out.push([a[0] + dx * t, a[1] + dy * t]);
        }
        if !(closed && index + 1 == edge_count) && index + 1 < n {
            out.push(b);
        }
    }
    Some(out)
}

fn gradient_t(gradient: &Gradient, point: [f32; 2]) -> f32 {
    match gradient.kind() {
        GradientKind::Linear { start, end } => {
            let dx = end[0] - start[0];
            let dy = end[1] - start[1];
            let denom = dx * dx + dy * dy;
            if denom <= 1e-12 { 0.5 } else { ((point[0] - start[0]) * dx + (point[1] - start[1]) * dy) / denom }
        }
        GradientKind::LinearAngle { .. } => 0.5,
        GradientKind::Radial { center, radius, rotation } => {
            let dx = point[0] - center[0];
            let dy = point[1] - center[1];
            let (sin, cos) = rotation.sin_cos();
            let local_x = cos * dx + sin * dy;
            let local_y = -sin * dx + cos * dy;
            let rx = radius[0].max(1e-6);
            let ry = radius[1].max(1e-6);
            ((local_x / rx) * (local_x / rx) + (local_y / ry) * (local_y / ry)).sqrt()
        }
    }
}

fn sample_gradient_at(gradient: &Gradient, point: [f32; 2]) -> Color {
    gradient.sample(gradient_t(gradient, point))
}

/// Emits one gradient-coloured triangle, recursively subdividing it in four
/// while its vertices span more than 1/16 of the gradient ramp. Subdivision
/// keeps the stroke mesh geometry exact while giving each flat-coloured
/// triangle a narrow band of the gradient; the shared triangle budget bounds
/// the work and triggers the solid midpoint fallback on overflow.
#[allow(clippy::too_many_arguments)]
fn emit_gradient_triangle(
    gradient: &Gradient,
    a: [f32; 2],
    b: [f32; 2],
    c: [f32; 2],
    depth: usize,
    max_triangles: usize,
    tri_count: &mut usize,
    points: &mut Vec<[f32; 2]>,
    colors: &mut Vec<Color>,
) -> bool {
    if *tri_count >= max_triangles {
        return false;
    }
    let ta = gradient_t(gradient, a);
    let tb = gradient_t(gradient, b);
    let tc = gradient_t(gradient, c);
    let min_t = ta.min(tb).min(tc);
    let max_t = ta.max(tb).max(tc);
    if depth >= MAX_GRADIENT_STROKE_SUBDIVISION_DEPTH || max_t - min_t <= 0.0625 {
        let centroid = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0];
        points.extend([a, b, c]);
        colors.push(sample_gradient_at(gradient, centroid));
        *tri_count += 1;
        return true;
    }
    let midpoint = |p: [f32; 2], q: [f32; 2]| [(p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5];
    let ab = midpoint(a, b);
    let bc = midpoint(b, c);
    let ca = midpoint(c, a);
    emit_gradient_triangle(gradient, a, ab, ca, depth + 1, max_triangles, tri_count, points, colors)
        && emit_gradient_triangle(gradient, ab, b, bc, depth + 1, max_triangles, tri_count, points, colors)
        && emit_gradient_triangle(gradient, ca, bc, c, depth + 1, max_triangles, tri_count, points, colors)
        && emit_gradient_triangle(gradient, ab, bc, ca, depth + 1, max_triangles, tri_count, points, colors)
}

fn svg_length(value: Option<&str>, reference: f32) -> Option<f32> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    let (number, percent) = match raw.strip_suffix('%') {
        Some(number) => (number.trim(), true),
        None => (raw.strip_suffix("px").unwrap_or(raw).trim(), false),
    };
    let number = number.parse::<f32>().ok().filter(|number| number.is_finite())?;
    let length = if percent { number / 100.0 * reference } else { number };
    (length.is_finite() && length > 0.0).then(|| length.clamp(1.0, 4096.0))
}

/// The viewport size a `<use>` gives its referenced `<symbol>`/`<svg>`:
/// `use` width/height, else the target's own width/height, else 100% of the
/// current SVG viewport (per SVG's default sizing of the referenced symbol).
fn svg_use_dimension(use_value: Option<&str>, target_value: Option<&str>, reference: f32) -> f32 {
    if let Some(value) = svg_length(use_value, reference) {
        return value;
    }
    if let Some(value) = svg_length(target_value, reference) {
        return value;
    }
    reference.clamp(1.0, 4096.0)
}

fn svg_viewport_matrix(view_box: Option<[f32; 4]>, width: f32, height: f32, preserve: Option<&str>) -> SvgMatrix {
    let Some([vx, vy, vw, vh]) = view_box else { return SvgMatrix::IDENTITY };
    if !(width > 0.0 && height > 0.0 && vw > 0.0 && vh > 0.0) {
        return SvgMatrix::IDENTITY;
    }
    let sx = width / vw;
    let sy = height / vh;
    let lower = preserve.unwrap_or("").to_ascii_lowercase();
    let tokens = || lower.split(|ch: char| ch.is_whitespace() || ch == ',').filter(|token| !token.is_empty());
    if tokens().any(|token| token == "none") {
        let e = -vx * sx;
        let f = -vy * sy;
        return SvgMatrix { a: sx, b: 0.0, c: 0.0, d: sy, e, f };
    }
    let slice = tokens().any(|token| token == "slice");
    let scale = if slice { sx.max(sy) } else { sx.min(sy) };
    let align_x = if lower.contains("xmin") {
        0.0
    } else if lower.contains("xmax") {
        1.0
    } else {
        0.5
    };
    let align_y = if lower.contains("ymin") {
        0.0
    } else if lower.contains("ymax") {
        1.0
    } else {
        0.5
    };
    let e = (width - vw * scale) * align_x - vx * scale;
    let f = (height - vh * scale) * align_y - vy * scale;
    if !(scale.is_finite() && e.is_finite() && f.is_finite()) {
        return SvgMatrix::IDENTITY;
    }
    SvgMatrix { a: scale, b: 0.0, c: 0.0, d: scale, e, f }
}

fn nested_svg_matrix(node: &HtmlNode, viewport: [f32; 2]) -> SvgMatrix {
    let Some(view_box) = svg_view_box(node.attr("viewbox")) else {
        return SvgMatrix::IDENTITY;
    };
    let width = svg_length(node.attr("width"), viewport[0]).unwrap_or(view_box[2].clamp(1.0, 4096.0));
    let height = svg_length(node.attr("height"), viewport[1]).unwrap_or(view_box[3].clamp(1.0, 4096.0));
    svg_viewport_matrix(Some(view_box), width, height, node.attr("preserveaspectratio"))
}

/// Parses an SVG `stroke-dasharray` value. `none`, empty or invalid values
/// become a solid stroke; comma/space lists, odd lists, zero lengths and caps
/// are normalized by Rune's `StrokeStyle`.
fn svg_dasharray(attr: Option<&str>) -> Vec<f32> {
    let Some(value) = attr.map(str::trim) else { return Vec::new() };
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    let mut dashes = Vec::new();
    for token in value.split(|ch: char| ch == ',' || ch.is_whitespace()).filter(|token| !token.is_empty()) {
        if dashes.len() >= 64 {
            return Vec::new();
        }
        let Ok(number) = token.trim_end_matches("px").parse::<f32>() else { return Vec::new() };
        if !number.is_finite() || number < 0.0 {
            return Vec::new();
        }
        dashes.push(number);
    }
    if dashes.is_empty() { Vec::new() } else { dashes }
}

fn svg_points_bounds(points: &[[f32; 2]]) -> Option<[f32; 4]> {
    let (mut min_x, mut min_y, mut max_x, mut max_y) =
        (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for point in points {
        if !point[0].is_finite() || !point[1].is_finite() {
            continue;
        }
        min_x = min_x.min(point[0]);
        min_y = min_y.min(point[1]);
        max_x = max_x.max(point[0]);
        max_y = max_y.max(point[1]);
    }
    (min_x <= max_x && min_y <= max_y).then_some([min_x, min_y, max_x - min_x, max_y - min_y])
}

/// A paint from an SVG colour attribute. `none`/`transparent` draw nothing;
/// `currentColor` and unrecognised spellings fall back to the document text
/// colour, so a document cannot fail to draw because of a CSS word we lack.
fn svg_paint(attr: Option<&str>, fallback: Color, current: Color, opacity: f32) -> Option<Color> {
    let value = attr?.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("transparent") {
        return None;
    }
    let base = parse_svg_color(value, fallback, current)?;
    Some(base.alpha((base.a * opacity.clamp(0.0, 1.0)).min(1.0)))
}

/// Parses an SVG colour word, hex colour or `rgb()`/`currentColor` value.
/// `none` returns `None`; unknown spellings use `fallback`.
fn parse_svg_color(value: &str, fallback: Color, current: Color) -> Option<Color> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return None;
    }
    if value.eq_ignore_ascii_case("transparent") {
        return Some(Color::TRANSPARENT);
    }
    if value.eq_ignore_ascii_case("currentcolor") {
        return Some(current);
    }
    if let Some(color) = rune::color::hex(value) {
        return Some(color);
    }
    if let Some(inner) = value.strip_prefix("rgb(").and_then(|rest| rest.strip_suffix(')')) {
        let channels: Vec<f32> = inner
            .split(|ch: char| ch == ',' || ch.is_whitespace())
            .filter_map(|part| part.trim_end_matches('%').parse::<f32>().ok())
            .take(3)
            .collect();
        if channels.len() == 3 && channels.iter().all(|value| (0.0..=255.0).contains(value)) {
            return Some(Color {
                r: rune::color::srgb_decode(channels[0] / 255.0),
                g: rune::color::srgb_decode(channels[1] / 255.0),
                b: rune::color::srgb_decode(channels[2] / 255.0),
                a: 1.0,
            });
        }
        return Some(fallback);
    }
    Some(match value.to_ascii_lowercase().as_str() {
        "black" => Color::BLACK,
        "white" => Color::WHITE,
        "red" => Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 },
        "green" => Color { r: 0.0, g: 0.5, b: 0.0, a: 1.0 },
        "blue" => Color { r: 0.0, g: 0.0, b: 1.0, a: 1.0 },
        "gray" | "grey" => Color { r: 0.5, g: 0.5, b: 0.5, a: 1.0 },
        "yellow" => Color { r: 1.0, g: 1.0, b: 0.0, a: 1.0 },
        "orange" => Color { r: 1.0, g: 0.65, b: 0.0, a: 1.0 },
        "purple" => Color { r: 0.5, g: 0.0, b: 0.5, a: 1.0 },
        "cyan" | "aqua" => Color { r: 0.0, g: 1.0, b: 1.0, a: 1.0 },
        "magenta" | "fuchsia" => Color { r: 1.0, g: 0.0, b: 1.0, a: 1.0 },
        _ => fallback,
    })
}

fn rect_points(x: f32, y: f32, width: f32, height: f32, matrix: SvgMatrix) -> Vec<[f32; 2]> {
    vec![
        matrix.apply([x, y]),
        matrix.apply([x + width, y]),
        matrix.apply([x + width, y + height]),
        matrix.apply([x, y + height]),
    ]
}

fn ellipse_points(cx: f32, cy: f32, rx: f32, ry: f32, matrix: SvgMatrix) -> Vec<[f32; 2]> {
    let steps = ((rx.max(ry) / 2.0).sqrt() * 12.0).ceil().clamp(12.0, 72.0) as usize;
    (0..steps)
        .map(|index| {
            let angle = TAU * index as f32 / steps as f32;
            matrix.apply([cx + rx * angle.cos(), cy + ry * angle.sin()])
        })
        .collect()
}

/// The SVG transform subset: `matrix`, `translate`, `scale`, `rotate` and the
/// skews, composed in attribute order into one affine matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SvgMatrix {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl SvgMatrix {
    const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }

    fn apply(self, point: [f32; 2]) -> [f32; 2] {
        [self.a * point[0] + self.c * point[1] + self.e, self.b * point[0] + self.d * point[1] + self.f]
    }

    /// `outer` after `inner`: the parent's transform wraps the child's.
    fn compose(self, inner: Self) -> Self {
        Self {
            a: self.a * inner.a + self.c * inner.b,
            b: self.b * inner.a + self.d * inner.b,
            c: self.a * inner.c + self.c * inner.d,
            d: self.b * inner.c + self.d * inner.d,
            e: self.a * inner.e + self.c * inner.f + self.e,
            f: self.b * inner.e + self.d * inner.f + self.f,
        }
    }

    fn parse(attr: Option<&str>) -> Self {
        let Some(attr) = attr else { return Self::IDENTITY };
        let bytes = attr.as_bytes();
        let mut result = Self::IDENTITY;
        let mut index = 0usize;
        while index < bytes.len().min(4096) {
            while index < bytes.len() && matches!(bytes[index], b' ' | b'\t' | b'\n' | b'\r' | b',') {
                index += 1;
            }
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
                index += 1;
            }
            if start == index || bytes.get(index) != Some(&b'(') {
                break;
            }
            let name = &attr[start..index];
            index += 1;
            let args_start = index;
            let mut depth = 1usize;
            while index < bytes.len() && depth > 0 {
                match bytes[index] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                index += 1;
            }
            let args = &attr[args_start..index.saturating_sub(1)];
            let numbers = svg_numbers(args, 8).unwrap_or_default();
            result = result.compose(Self::function(name, &numbers));
        }
        result
    }

    fn function(name: &str, n: &[f32]) -> Self {
        let at = |index: usize, default: f32| n.get(index).copied().unwrap_or(default);
        match name.to_ascii_lowercase().as_str() {
            "matrix" if n.len() >= 6 => {
                Self { a: at(0, 1.0), b: at(1, 0.0), c: at(2, 0.0), d: at(3, 1.0), e: at(4, 0.0), f: at(5, 0.0) }
            }
            "translate" => Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: at(0, 0.0), f: at(1, 0.0) },
            "scale" => {
                Self { a: at(0, 1.0), b: 0.0, c: 0.0, d: n.get(1).copied().unwrap_or(at(0, 1.0)), e: 0.0, f: 0.0 }
            }
            "rotate" if !n.is_empty() => {
                let radians = at(0, 0.0).to_radians();
                let (sin, cos) = radians.sin_cos();
                let rotation = Self { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 };
                if n.len() >= 3 {
                    Self::translate(at(1, 0.0), at(2, 0.0))
                        .compose(rotation)
                        .compose(Self::translate(-at(1, 0.0), -at(2, 0.0)))
                } else {
                    rotation
                }
            }
            "skewx" => Self { a: 1.0, b: 0.0, c: at(0, 0.0).to_radians().tan(), d: 1.0, e: 0.0, f: 0.0 },
            "skewy" => Self { a: 1.0, b: at(0, 0.0).to_radians().tan(), c: 0.0, d: 1.0, e: 0.0, f: 0.0 },
            _ => Self::IDENTITY,
        }
    }

    fn translate(x: f32, y: f32) -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: x, f: y }
    }
}

/// A path sink that applies a group transform to every point Rune's SVG path
/// parser emits. Arcs are sampled into short straight segments.
struct TransformedPath {
    path: Path,
    matrix: SvgMatrix,
    started: bool,
}

impl TransformedPath {
    fn new(matrix: SvgMatrix) -> Self {
        Self { path: Path::new(), matrix, started: false }
    }
}

impl SvgPathSink for TransformedPath {
    fn is_empty(&self) -> bool {
        !self.started
    }

    fn move_to(&mut self, point: [f32; 2]) {
        self.started = true;
        let path = std::mem::take(&mut self.path);
        self.path = path.move_to(self.matrix.apply(point));
    }

    fn line_to(&mut self, point: [f32; 2]) {
        let path = std::mem::take(&mut self.path);
        self.path = path.line_to(self.matrix.apply(point));
    }

    fn quad_to(&mut self, control: [f32; 2], point: [f32; 2]) {
        let path = std::mem::take(&mut self.path);
        self.path = path.quad_to(self.matrix.apply(control), self.matrix.apply(point));
    }

    fn curve_to(&mut self, first: [f32; 2], second: [f32; 2], point: [f32; 2]) {
        let path = std::mem::take(&mut self.path);
        self.path = path.cubic_to(self.matrix.apply(first), self.matrix.apply(second), self.matrix.apply(point));
    }

    #[allow(clippy::too_many_arguments)]
    fn arc_to(&mut self, from: [f32; 2], rx: f32, ry: f32, angle: f32, large: bool, sweep: bool, to: [f32; 2]) {
        for point in svg_arc_points(from, rx, ry, angle, large, sweep, to) {
            let path = std::mem::take(&mut self.path);
            self.path = path.line_to(self.matrix.apply(point));
        }
    }

    fn close(&mut self) {
        let path = std::mem::take(&mut self.path);
        self.path = path.close();
    }
}

fn curve_steps(length: f32) -> usize {
    if !length.is_finite() || length <= 0.0 {
        return 1;
    }
    ((length / 0.1).sqrt() * 0.5).ceil().clamp(1.0, 256.0) as usize
}

/// A path sink that captures each flattened subpath as a polyline in final
/// coordinates for gradient stroke expansion (Rune's `Path` keeps its subpaths
/// internal, so the SVG path is walked with the same flattening rules).
struct SvgStrokeSink {
    subpaths: Vec<SvgStrokeSubpath>,
    current: Vec<[f32; 2]>,
    subpath_start: [f32; 2],
    cursor: [f32; 2],
    matrix: SvgMatrix,
    overflow: bool,
    points: usize,
}

impl SvgStrokeSink {
    fn new(matrix: SvgMatrix) -> Self {
        Self {
            subpaths: Vec::new(),
            current: Vec::new(),
            subpath_start: [0.0, 0.0],
            cursor: [0.0, 0.0],
            matrix,
            overflow: false,
            points: 0,
        }
    }

    fn finish_current(&mut self, closed: bool) {
        if self.current.is_empty() {
            return;
        }
        let points = std::mem::take(&mut self.current);
        if points.len() >= 2 {
            self.subpaths.push(SvgStrokeSubpath { points, closed });
        }
    }

    fn push_point(&mut self, point: [f32; 2]) {
        if self.overflow {
            return;
        }
        if self.points >= MAX_SVG_STROKE_POINTS {
            self.overflow = true;
            return;
        }
        self.points += 1;
        self.current.push(self.matrix.apply(point));
    }

    fn ensure_current(&mut self) {
        if self.current.is_empty() {
            let cursor = self.cursor;
            self.push_point(cursor);
        }
    }

    fn finish(mut self) -> (Vec<SvgStrokeSubpath>, bool) {
        self.finish_current(false);
        (self.subpaths, self.overflow)
    }
}

impl SvgPathSink for SvgStrokeSink {
    fn is_empty(&self) -> bool {
        self.subpaths.is_empty() && self.current.is_empty()
    }

    fn move_to(&mut self, p: [f32; 2]) {
        self.finish_current(false);
        self.subpath_start = p;
        self.cursor = p;
        self.current.clear();
        self.push_point(p);
    }

    fn line_to(&mut self, p: [f32; 2]) {
        if self.current.is_empty() {
            let cursor = self.cursor;
            self.push_point(cursor);
        }
        self.push_point(p);
        self.cursor = p;
    }

    fn quad_to(&mut self, c: [f32; 2], p: [f32; 2]) {
        self.ensure_current();
        let a = self.cursor;
        let steps = curve_steps(point_distance(a, c) + point_distance(c, p));
        for index in 1..=steps {
            let t = index as f32 / steps as f32;
            let u = 1.0 - t;
            let point =
                [u * u * a[0] + 2.0 * u * t * c[0] + t * t * p[0], u * u * a[1] + 2.0 * u * t * c[1] + t * t * p[1]];
            self.push_point(point);
        }
        self.cursor = p;
    }

    fn curve_to(&mut self, first: [f32; 2], second: [f32; 2], p: [f32; 2]) {
        self.ensure_current();
        let a = self.cursor;
        let steps = curve_steps(point_distance(a, first) + point_distance(first, second) + point_distance(second, p));
        for index in 1..=steps {
            let t = index as f32 / steps as f32;
            let u = 1.0 - t;
            let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            let point = [
                b0 * a[0] + b1 * first[0] + b2 * second[0] + b3 * p[0],
                b0 * a[1] + b1 * first[1] + b2 * second[1] + b3 * p[1],
            ];
            self.push_point(point);
        }
        self.cursor = p;
    }

    #[allow(clippy::too_many_arguments)]
    fn arc_to(&mut self, from: [f32; 2], rx: f32, ry: f32, angle: f32, large: bool, sweep: bool, to: [f32; 2]) {
        self.ensure_current();
        for point in svg_arc_points(from, rx, ry, angle, large, sweep, to) {
            self.push_point(point);
        }
        self.cursor = to;
    }

    fn close(&mut self) {
        if !self.current.is_empty() {
            let points = std::mem::take(&mut self.current);
            if points.len() >= 2 {
                self.subpaths.push(SvgStrokeSubpath { points, closed: true });
            }
        }
        self.cursor = self.subpath_start;
    }
}

/// Endpoint-to-centre arc parameterisation, sampled into points (the SVG spec's
/// algorithm, with radii scaled up when they cannot span the endpoints).
fn svg_arc_points(
    from: [f32; 2],
    rx: f32,
    ry: f32,
    angle: f32,
    large: bool,
    sweep: bool,
    to: [f32; 2],
) -> Vec<[f32; 2]> {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx <= 0.0 || ry <= 0.0 || from == to {
        return vec![to];
    }
    let phi = angle.to_radians();
    let (cos, sin) = phi.sin_cos();
    let (dx, dy) = ((from[0] - to[0]) / 2.0, (from[1] - to[1]) / 2.0);
    let (x1, y1) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let (mut rx2, mut ry2) = (rx * rx, ry * ry);
    let lambda = x1 * x1 / rx2 + y1 * y1 / ry2;
    if lambda > 1.0 {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
        (rx2, ry2) = (rx * rx, ry * ry);
    }
    let sign = if large == sweep { -1.0 } else { 1.0 };
    let numerator = (rx2 * ry2 - rx2 * y1 * y1 - ry2 * x1 * x1).max(0.0);
    let denominator = (rx2 * y1 * y1 + ry2 * x1 * x1).max(1e-6);
    let coefficient = sign * (numerator / denominator).sqrt();
    let (cx1, cy1) = (coefficient * rx * y1 / ry, coefficient * -ry * x1 / rx);
    let cx = cos * cx1 - sin * cy1 + (from[0] + to[0]) / 2.0;
    let cy = sin * cx1 + cos * cy1 + (from[1] + to[1]) / 2.0;
    let start = ((y1 - cy1) / ry).atan2((x1 - cx1) / rx);
    let mut delta = ((-y1 - cy1) / ry).atan2((-x1 - cx1) / rx) - start;
    if sweep && delta < 0.0 {
        delta += TAU;
    } else if !sweep && delta > 0.0 {
        delta -= TAU;
    }
    let steps = (delta.abs() / (FRAC_PI_2 / 4.0)).ceil().clamp(2.0, 64.0) as usize;
    (1..=steps)
        .map(|index| {
            let theta = start + delta * index as f32 / steps as f32;
            let (cos_t, sin_t) = theta.sin_cos();
            [cos * rx * cos_t - sin * ry * sin_t + cx, sin * rx * cos_t + cos * ry * sin_t + cy]
        })
        .collect()
}

/// An `<area>`'s shape from its `shape` attribute (L-12).
fn area_shape(attr: Option<&str>) -> crate::AreaShape {
    match attr.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("rect") | Some("rectangle") => crate::AreaShape::Rect,
        Some("circle") | Some("circ") => crate::AreaShape::Circle,
        Some("poly") | Some("polygon") => crate::AreaShape::Poly,
        _ => crate::AreaShape::Default,
    }
}

/// An `<area>`'s `coords`, parsed as the comma-separated numbers HTML allows.
fn area_coords(attr: Option<&str>) -> Vec<f32> {
    attr.unwrap_or_default()
        .split(',')
        .filter_map(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .collect()
}

/// The drawn hit box of one `<area>` (L-12).
///
/// `coords` are in the image's natural pixels and scale with it. `rect` and
/// `default` are exact; `circle` and `poly` return the box around their points.
/// A malformed rect/circle/poly falls back to the whole picture rather than a
/// zero-size box.
fn area_hit_box(shape: crate::AreaShape, coords: &[f32], natural: [f32; 2], width: f32, height: f32) -> [f32; 4] {
    let scale_x = width / natural[0].max(1.0);
    let scale_y = height / natural[1].max(1.0);
    let clamp_x = |value: f32| value.clamp(0.0, width);
    let clamp_y = |value: f32| value.clamp(0.0, height);
    let boxed = |left: f32, top: f32, right: f32, bottom: f32| {
        let (left, right) = (clamp_x(left.min(right)), clamp_x(left.max(right)));
        let (top, bottom) = (clamp_y(top.min(bottom)), clamp_y(top.max(bottom)));
        [left, top, (right - left).max(0.0), (bottom - top).max(0.0)]
    };
    match shape {
        crate::AreaShape::Rect if coords.len() >= 4 => {
            boxed(coords[0] * scale_x, coords[1] * scale_y, coords[2] * scale_x, coords[3] * scale_y)
        }
        crate::AreaShape::Circle if coords.len() >= 3 => {
            let (cx, cy, radius) = (coords[0] * scale_x, coords[1] * scale_y, coords[2].abs());
            let radius_x = radius * scale_x;
            let radius_y = radius * scale_y;
            boxed(cx - radius_x, cy - radius_y, cx + radius_x, cy + radius_y)
        }
        crate::AreaShape::Poly if coords.len() >= 4 => {
            let mut left = f32::INFINITY;
            let mut top = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            let mut bottom = f32::NEG_INFINITY;
            for pair in coords.as_chunks::<2>().0 {
                left = left.min(pair[0] * scale_x);
                top = top.min(pair[1] * scale_y);
                right = right.max(pair[0] * scale_x);
                bottom = bottom.max(pair[1] * scale_y);
            }
            boxed(left, top, right, bottom)
        }
        _ => [0.0, 0.0, width, height],
    }
}
