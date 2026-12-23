// SPDX-License-Identifier: Apache-2.0

//! The content of one table cell of the HTML fold: its flat text, and its
//! structure as cell blocks when it is rich.

use scraper::ElementRef;
use scraper::node::Node;

use super::table::cell_table;
use super::{
    CONTAINERS, EMBEDDED, FIGURE, SKIPPED, alt_caption, anchor_of, child_element, figcaptions,
    first_href, inline_mark, is_caption, language_class, link_mark, own_pictures, stands_apart,
};
use crate::parse::Image;
use crate::proto::v1 as pb;
use crate::spans::{Inline, MAX_RESUMED_BYTES, Mark};

/// One table cell's text and the runs inside it.
///
/// Deliberately not [`Walk::flatten`]: a cell is flattened without emitting
/// anything, because a block event between a `TableRow` and its `TableEnd`
/// would break the stream's document order.
pub(super) fn cell_inline(cell: &ElementRef<'_>) -> (String, Vec<pb::InlineSpan>) {
    let mut inline = Inline::default();
    cell_children(cell, &mut inline);
    let (text, spans) = inline.take();
    (text, spans)
}

/// Walk one cell subtree into a flattener, recording the runs its inline
/// elements declare and flattening everything else.
fn cell_children(element: &ElementRef<'_>, inline: &mut Inline) {
    for node in element.children() {
        match node.value() {
            Node::Text(text) => inline.push(text),
            Node::Element(_) => {
                let child = ElementRef::wrap(node).expect("an element node wraps");
                let name = child.value().name().to_ascii_lowercase();
                if SKIPPED.contains(&name.as_str()) {
                    continue;
                }
                if name == "br" {
                    inline.push_verbatim("\n");
                    continue;
                }
                let link = (name == "a").then(|| link_mark(&child)).flatten();
                let mark = link.clone().or_else(|| inline_mark(&child, &name));
                match (link.is_some(), mark) {
                    (true, Some(mark)) => inline.open_link_mark(mark),
                    (false, Some(mark)) => inline.open(mark),
                    (_, None) => {
                        // A block inside a cell is a word boundary, not a
                        // run: its text joins the cell's.
                        inline.space();
                        cell_children(&child, inline);
                        inline.space();
                        continue;
                    }
                }
                cell_children(&child, inline);
                if link.is_some() {
                    inline.close_link();
                } else {
                    inline.close();
                }
            }
            _ => {}
        }
    }
}

/// Whether a cell is rich: it holds nested block structure (a table, a
/// list, a heading, a picture, a `pre` with inline structure inside it) or
/// the inline formatting a flat projection cannot say (`u`, `ins`, `sub`,
/// `sup`). Then its content becomes a group of blocks beside the flat text.
pub(super) fn is_rich_cell(cell: &ElementRef<'_>) -> bool {
    let mut stack: Vec<ElementRef<'_>> = cell.child_elements().collect();
    while let Some(element) = stack.pop() {
        let name = element.value().name();
        match name {
            _ if SKIPPED.contains(&name) => {}
            "table" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "u" | "ins"
            | "sub" | "sup" => return true,
            // A `pre` is a code block, which flat text carries; one holding
            // inline elements has structure the flat text cannot say.
            "pre" if element.child_elements().next().is_some() => return true,
            _ if !own_pictures(&element).is_empty() => return true,
            "svg" => {}
            _ => stack.extend(element.child_elements()),
        }
    }
    false
}

/// A rich cell's content as cell blocks: the nested tables, lists,
/// headings, pictures and structured code the flat text flattens away, with
/// the prose between them as paragraphs, all in document order.
///
/// This is a second, structured walk beside the flat one, and it emits
/// nothing: no block events may stream between a `TableRow` and its
/// `TableEnd`, so the blocks ride on the cell itself.
pub(super) fn cell_blocks(
    cell: &ElementRef<'_>,
    source: &pb::CollectorSource,
) -> Vec<pb::CellBlock> {
    let mut walk = CellBlocks {
        source,
        blocks: Vec::new(),
        inline: Inline::default(),
        item: None,
        figcaptions: Vec::new(),
        href: None,
    };
    walk.children(cell);
    walk.flush();
    walk.blocks
}

/// The state of the structured cell walk.
struct CellBlocks<'s, 'd> {
    source: &'s pb::CollectorSource,
    /// The blocks built so far.
    blocks: Vec<pb::CellBlock>,
    /// The prose collected since the last block boundary.
    inline: Inline,
    /// The list item the next prose is the text of; its text is empty.
    item: Option<pb::TextBlock>,
    /// The captions of the figure being walked, until its first image takes
    /// them.
    figcaptions: Vec<ElementRef<'d>>,
    /// The link around the walk.
    href: Option<Href<'d>>,
}

/// A link that pictures inside it carry too.
struct Href<'d> {
    destination: &'d str,
    /// The bytes its copies hold so far. A long destination around many
    /// pictures stops being copied at [`MAX_RESUMED_BYTES`].
    copied: usize,
}

impl<'d> Href<'d> {
    fn of(link: &ElementRef<'d>) -> Option<Self> {
        let destination = link.attr("href")?.trim();
        Some(Self {
            destination,
            copied: 0,
        })
    }

    fn copy(&mut self) -> Option<String> {
        self.copied += self.destination.len();
        (self.copied <= MAX_RESUMED_BYTES || self.copied == self.destination.len())
            .then(|| self.destination.to_owned())
    }
}

impl<'d> CellBlocks<'_, 'd> {
    /// One level of a rich cell's content: block elements become blocks,
    /// everything between them collects as prose.
    fn children(&mut self, element: &ElementRef<'d>) {
        for node in element.children() {
            if let Node::Text(text) = node.value() {
                self.inline.push(text);
            } else if let Some(child) = ElementRef::wrap(node) {
                self.child(&child);
            }
        }
    }

    fn child(&mut self, child: &ElementRef<'d>) {
        let name = child.value().name();
        match name {
            _ if SKIPPED.contains(&name) => {}
            "table" => {
                self.flush();
                self.blocks.push(pb::CellBlock {
                    kind: Some(pb::cell_block::Kind::Table(cell_table(child, self.source))),
                });
            }
            "ul" | "ol" => {
                self.flush();
                self.list(child, name == "ol", 1);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                let mut inline = Inline::default();
                cell_runs(child, &mut inline, Text::Prose);
                let (text, spans) = inline.take();
                if !text.is_empty() {
                    let mut block =
                        cell_text_block(pb::BlockLabel::SectionHeader, text, spans, self.source);
                    block.level = Some(u32::from(name.as_bytes()[1] - b'0'));
                    block.anchor_id = anchor_of(child);
                    self.blocks.push(into_cell_text(block));
                }
                self.pictures_in(child);
            }
            "pre" if child.child_elements().next().is_some() => {
                self.flush();
                self.pre(child);
                self.pictures_in(child);
            }
            // A container is a boundary, not a block of its own: its
            // content joins the cell's sequence.
            _ if name != "figure" && CONTAINERS.contains(&name) => {
                self.flush();
                self.children(child);
                self.flush();
            }
            _ => self.run(child),
        }
    }

    /// An element inside prose: the run it covers, its text, and any picture
    /// in it as a block that splits the prose where the picture stands.
    fn run(&mut self, element: &ElementRef<'d>) {
        let name = element.value().name();
        if SKIPPED.contains(&name) {
            return;
        }
        if name == "br" {
            // A break before any text breaks no line.
            if !self.inline.is_empty() {
                self.inline.push_verbatim("\n");
            }
            return;
        }
        if name == "figure" {
            self.figure(element);
            return;
        }
        let pictures = own_pictures(element);
        if !pictures.is_empty() {
            self.flush();
            self.pictures(name, pictures);
            return;
        }
        if EMBEDDED.contains(&name) {
            // No picture: whatever text it holds, and no search inside.
            cell_run_element(element, &mut self.inline, Text::Prose);
            return;
        }
        let link = (name == "a").then(|| link_mark(element)).flatten();
        let is_link = link.is_some();
        let outer = is_link.then(|| std::mem::replace(&mut self.href, Href::of(element)));
        let mark = link.or_else(|| inline_mark(element, name));
        let is_run = mark.is_some();
        match mark {
            Some(mark) if is_link => self.inline.open_link_mark(mark),
            Some(mark) => self.inline.open(mark),
            None => self.inline.space(),
        }
        for node in element.children() {
            if let Node::Text(text) = node.value() {
                self.inline.push(text);
            } else if let Some(child) = ElementRef::wrap(node) {
                self.run(&child);
            }
        }
        if is_link {
            self.inline.close_link();
        } else if is_run {
            self.inline.close();
        } else {
            self.inline.space();
        }
        if let Some(outer) = outer {
            self.href = outer;
        }
    }

    /// A `figure`, by the rule it has outside a cell: every `figcaption`
    /// right after the first image, or last when there is no image.
    fn figure(&mut self, figure: &ElementRef<'d>) {
        self.flush();
        let outer = std::mem::replace(&mut self.figcaptions, figcaptions(figure));
        for node in figure.children() {
            if let Node::Text(text) = node.value() {
                self.inline.push(text);
            } else if let Some(child) = ElementRef::wrap(node)
                && !is_caption(&child)
            {
                self.child(&child);
            }
        }
        self.flush();
        for caption in std::mem::take(&mut self.figcaptions) {
            self.caption(&caption, FIGURE);
        }
        self.figcaptions = outer;
    }

    /// One `figcaption` as a caption block.
    fn caption(&mut self, element: &ElementRef<'d>, role: &str) {
        let mut inline = Inline::default();
        cell_runs(element, &mut inline, Text::Caption);
        let hyperlink = inline.hyperlink().or_else(|| first_href(element));
        let (text, spans) = inline.take();
        let mut block = cell_text_block(pb::BlockLabel::Caption, text, spans, self.source);
        block.role = role.to_owned();
        block.hyperlink = hyperlink;
        block.anchor_id = anchor_of(element);
        self.blocks.push(into_cell_text(block));
        self.pictures_in(element);
    }

    /// The pictures inside an element whose text is a block of its own,
    /// right after that block.
    fn pictures_in(&mut self, element: &ElementRef<'d>) {
        for child in element.child_elements() {
            let name = child.value().name();
            if SKIPPED.contains(&name) {
                continue;
            }
            let outer = (name == "a" && link_mark(&child).is_some())
                .then(|| std::mem::replace(&mut self.href, Href::of(&child)));
            let pictures = own_pictures(&child);
            if !pictures.is_empty() {
                self.pictures(name, pictures);
            } else if !EMBEDDED.contains(&name) {
                self.pictures_in(&child);
            }
            if let Some(outer) = outer {
                self.href = outer;
            }
        }
    }

    /// The pictures one element places, the first with the captions waiting
    /// for it, an `<img>` else with its alternative text.
    fn pictures(&mut self, name: &str, pictures: Vec<Image>) {
        for mut image in pictures {
            if image.hyperlink.is_none() {
                image.hyperlink = self.href.as_mut().and_then(Href::copy);
            }
            let alt = (name == "img").then(|| alt_caption(&image)).flatten();
            self.blocks.push(cell_image_block(image, self.source));
            let captions = std::mem::take(&mut self.figcaptions);
            if captions.is_empty()
                && let Some(alt) = alt
            {
                let mut block = cell_text_block(alt.label, alt.text, alt.spans, self.source);
                block.hyperlink = alt.hyperlink;
                self.blocks.push(into_cell_text(block));
            }
            let roles = std::iter::once("").chain(std::iter::repeat(FIGURE));
            for (caption, role) in captions.into_iter().zip(roles) {
                self.caption(&caption, role);
            }
        }
    }

    /// The prose since the last block: the text of the list item it opens,
    /// else one paragraph. Runs still open go on after it.
    fn flush(&mut self) {
        if self.inline.is_empty() {
            return;
        }
        let (text, spans) = self.inline.cut();
        let block = match self.item.take() {
            Some(item) => pb::TextBlock {
                text,
                spans,
                ..item
            },
            None => cell_text_block(pb::BlockLabel::Paragraph, text, spans, self.source),
        };
        self.blocks.push(into_cell_text(block));
    }

    /// A list inside a rich cell: one list-item block per `li`, a nested
    /// list following the item it belongs to.
    fn list(&mut self, list: &ElementRef<'d>, ordered: bool, depth: u32) {
        // As on the document level: a marker exists only when the source
        // numbered the list itself.
        let start: Option<u64> = list
            .attr("start")
            .and_then(|start| start.trim().parse().ok())
            .filter(|_| ordered);
        let mut counter = start;
        for child in list.child_elements() {
            match child.value().name() {
                "li" => {
                    let marker = counter.map(|n| format!("{n}."));
                    if let Some(n) = counter.as_mut() {
                        *n += 1;
                    }
                    self.list_item(&child, ordered, depth, marker);
                }
                "ul" => self.list(&child, false, depth + 1),
                "ol" => self.list(&child, true, depth + 1),
                // A wrapper around items is transparent.
                "div" => self.list(&child, ordered, depth),
                // Anything else keeps its text, as a paragraph between
                // the items around it.
                _ => {
                    self.run(&child);
                    self.flush();
                }
            }
        }
    }

    /// One `li`: the prose before its first picture or nested list is the
    /// item's text, and prose after one a further paragraph, as outside a
    /// cell.
    fn list_item(
        &mut self,
        li: &ElementRef<'d>,
        ordered: bool,
        depth: u32,
        marker: Option<String>,
    ) {
        let item = pb::TextBlock {
            enumerated: ordered,
            marker,
            list_depth: Some(depth),
            anchor_id: anchor_of(li),
            ..cell_text_block(
                pb::BlockLabel::ListItem,
                String::new(),
                Vec::new(),
                self.source,
            )
        };
        let outer = self.item.replace(item);
        for node in li.children() {
            if let Node::Text(text) = node.value() {
                self.inline.push(text);
            } else if let Some(child) = ElementRef::wrap(node) {
                match child.value().name() {
                    name @ ("ul" | "ol") => {
                        self.flush();
                        self.list(&child, name == "ol", depth + 1);
                    }
                    _ => self.run(&child),
                }
            }
        }
        self.flush();
        self.item = outer;
    }

    /// A `pre` with inline structure: the text verbatim as a code block,
    /// every run code-styled, and the inner elements' own runs kept — the
    /// link inside stays a link rather than the whole becoming a bare
    /// backticked fragment.
    fn pre(&mut self, pre: &ElementRef<'d>) {
        let mut inline = Inline::default();
        inline.open(Mark::style(pb::SpanStyle::Code));
        cell_runs(pre, &mut inline, Text::Verbatim);
        inline.close();
        let (text, spans) = inline.take();
        if text.trim().is_empty() {
            return;
        }
        let mut block = cell_text_block(pb::BlockLabel::Code, text, spans, self.source);
        block.language = language_class(pre)
            .or_else(|| child_element(pre, "code").and_then(|code| language_class(&code)));
        block.anchor_id = anchor_of(pre);
        self.blocks.push(into_cell_text(block));
    }
}

/// One text block of a rich cell, stamped with the parse's provenance.
/// Its `index` is unused: the cell carrying it is its position.
fn cell_text_block(
    label: pb::BlockLabel,
    text: String,
    spans: Vec<pb::InlineSpan>,
    source: &pb::CollectorSource,
) -> pb::TextBlock {
    pb::TextBlock {
        label: label as i32,
        text,
        source: Some(source.clone()),
        spans,
        ..pb::TextBlock::default()
    }
}

/// Wrap a rich cell's text block as a cell block.
fn into_cell_text(block: pb::TextBlock) -> pb::CellBlock {
    pb::CellBlock {
        kind: Some(pb::cell_block::Kind::Text(block)),
    }
}

/// One image of a rich cell, as the wire's own image block.
fn cell_image_block(image: Image, source: &pb::CollectorSource) -> pb::CellBlock {
    pb::CellBlock {
        kind: Some(pb::cell_block::Kind::Image(pb::ImageBlock {
            index: 0,
            src: image.src,
            alt: image.alt,
            title: image.title,
            source_line: image.source_line,
            source: Some(source.clone()),
            anchor_id: image.anchor_id,
            width: image.width,
            height: image.height,
            hyperlink: image.hyperlink,
        })),
    }
}

/// What the text of an element is read as.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Text {
    Prose,
    /// The author's spacing is kept, as inside `pre`.
    Verbatim,
    /// Text inside a drawing or an object is no part of it.
    Caption,
}

/// Walk an inline subtree into a cell block's flattener, with the same marks
/// the flat walk records.
pub(super) fn cell_runs(element: &ElementRef<'_>, inline: &mut Inline, text: Text) {
    for node in element.children() {
        match node.value() {
            Node::Text(run) => {
                if text == Text::Verbatim {
                    inline.push_verbatim(run);
                } else {
                    inline.push(run);
                }
            }
            Node::Element(_) => {
                let child = ElementRef::wrap(node).expect("an element node wraps");
                cell_run_element(&child, inline, text);
            }
            _ => {}
        }
    }
}

/// One element's contribution to a cell block's runs: its own mark over
/// the run it covers, or its text flattened in with word boundaries.
fn cell_run_element(element: &ElementRef<'_>, inline: &mut Inline, text: Text) {
    let name = element.value().name().to_ascii_lowercase();
    if SKIPPED.contains(&name.as_str()) {
        return;
    }
    if text == Text::Caption && EMBEDDED.contains(&name.as_str()) {
        // A picture parts the words on its two sides, as an `<img>` does.
        if !own_pictures(element).is_empty() {
            inline.part();
        }
        return;
    }
    if text == Text::Caption && name == "img" {
        inline.part();
        return;
    }
    if text == Text::Caption && name == "picture" {
        // The blanks at its ends and around its sources lay out the source of
        // the page. One that is never closed holds the rest of the caption.
        let is_content = |node: Option<ego_tree::NodeRef<'_, Node>>| {
            node.is_some_and(|node| {
                ElementRef::wrap(node).is_none_or(|element| element.value().name() != "source")
            })
        };
        for node in element.children() {
            if let Some(child) = ElementRef::wrap(node) {
                cell_run_element(&child, inline, text);
            } else if let Node::Text(run) = node.value()
                && (!run.trim().is_empty()
                    || (is_content(node.prev_sibling()) && is_content(node.next_sibling())))
            {
                inline.push(run);
            }
        }
        return;
    }
    if name == "br" {
        inline.push_verbatim("\n");
        return;
    }
    let link = (name == "a").then(|| link_mark(element)).flatten();
    let mark = link.clone().or_else(|| inline_mark(element, &name));
    match (link.is_some(), mark) {
        (true, Some(mark)) => inline.open_link_mark(mark),
        (false, Some(mark)) => inline.open(mark),
        (_, None) => {
            // In a caption only a block parts words, as in a paragraph.
            let parts = text != Text::Caption || stands_apart(&name);
            if parts {
                inline.space();
            }
            cell_runs(element, inline, text);
            if parts {
                inline.space();
            }
            return;
        }
    }
    cell_runs(element, inline, text);
    if link.is_some() {
        inline.close_link();
    } else {
        inline.close();
    }
}
