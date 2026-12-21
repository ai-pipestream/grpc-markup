// SPDX-License-Identifier: Apache-2.0

//! The AsciiDoc fold: a line-oriented parser mapping the structural core
//! of the format plus the three constructs this fleet needs most —
//! delimited listing blocks as code, attribute entries as
//! metadata, and admonition paragraphs. It is a line machine, not a full
//! AsciiDoc implementation; what it deliberately skips is listed in
//! `docs/design.md`.
//!
//! Shape of the mapping, line by line:
//!
//! - `:name: value` attribute entries become `MarkupInfo.metadata`.
//! - `= Title` is `BLOCK_LABEL_TITLE` (first one; later ones are level-1
//!   section headers); `== Section` and deeper are
//!   `BLOCK_LABEL_SECTION_HEADER` at marker length minus one.
//! - Consecutive non-empty lines join into one paragraph, flushed at a
//!   blank line. A paragraph opening with `NOTE:` / `TIP:` / `IMPORTANT:`
//!   / `WARNING:` / `CAUTION:` carries `role: "admonition"` and the
//!   `admonition` kind that marker named.
//! - `*` and `.` list items nest by marker repetition (`**` is depth 2);
//!   `-` and `1.` are depth-1 items; `.`-markers and numbered markers are
//!   `enumerated`; the marker rides verbatim.
//! - `|===` delimits a table; each row is a line whose cells are split on
//!   `|`. A cell specifier (`2+`, `3*`, `^.^h`) sits before the `|` that
//!   opens its cell and is honoured rather than deleted: span factors
//!   become `column_span` / `row_span`, alignments become the cell's
//!   `align` and `valign`, a duplication factor applies one specifier to
//!   the cells that follow, an `h` marks the cell a header and the
//!   emphasis style letters put a run over the cell text. The first row is
//!   the header row. A `.Caption` line before the table lands on
//!   `TableStart`.
//! - `image::path[alt, k=v]` is an `ImageBlock`, the path verbatim (no
//!   `file:` URI mangling — this service never dereferences); a pending
//!   `.Caption` follows it as a `CAPTION` block.
//! - `----` fences a listing block, kept verbatim as `BLOCK_LABEL_CODE`;
//!   a `[source,lang]` attribute line before it declares the `language`.
//! - `[[id]]` on its own line names the block below it; `[[id]]` inside a
//!   paragraph comes out of the text and stays as an anchor run at the
//!   position it stood.

use std::collections::HashMap;

use crate::parse::{Block, Emitter, Image, ParseError, Table, scalar};
use crate::proto::v1 as pb;
use crate::spans::Inline;

mod table;
#[cfg(test)]
mod tests;

use table::{CellSpec, continue_cell, split_cell_spec, table_row};

/// The admonition labels AsciiDoc puts before a paragraph, each with the
/// kind it declares. The parser matched these and then kept only the fact
/// that one of them had matched.
const ADMONITIONS: &[(&str, pb::AdmonitionKind)] = &[
    ("NOTE:", pb::AdmonitionKind::Note),
    ("TIP:", pb::AdmonitionKind::Tip),
    ("IMPORTANT:", pb::AdmonitionKind::Important),
    ("WARNING:", pb::AdmonitionKind::Warning),
    ("CAUTION:", pb::AdmonitionKind::Caution),
];

/// Map one AsciiDoc document. Empty input is a valid empty parse.
///
/// # Errors
///
/// Only [`ParseError::ConsumerGone`]: like Markdown, AsciiDoc's own error
/// handling re-reads anything unrecognized as plain text.
pub fn fold(text: &str, emitter: &mut Emitter<'_>) -> Result<(), ParseError> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();

    // Attribute entries are the document's own metadata; they are gathered
    // up front so `info` can carry them, and skipped again in the walk.
    let mut metadata = HashMap::new();
    for line in &lines {
        if let Some((key, value)) = attribute_entry(line) {
            metadata.insert(key, scalar(value));
        }
    }
    emitter.info(None, metadata)?;

    let mut walk = Walk {
        emitter,
        title_taken: false,
        paragraph: Vec::new(),
        paragraph_line: 0,
        caption: None,
        pending_language: None,
        pending_anchor: None,
        in_table: false,
        table_row_index: 0,
        open_row: None,
        open_list_item: None,
        listing: None,
        open_content_blocks: Vec::new(),
        comment_delimiter: None,
    };
    walk.run(&lines)?;
    walk.finish()
}

/// `:name: value` (or `:name:` alone), the attribute-entry grammar.
fn attribute_entry(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix(':')?;
    let (name, value) = rest.split_once(':')?;
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some((name.to_owned(), value.trim().to_owned()))
}

/// A parsed list-item line: (marker as written, enumerated, depth, text).
fn list_item(line: &str) -> Option<(String, bool, u32, String)> {
    let trimmed = line.trim_start();
    let (marker, enumerated, depth) = if trimmed.starts_with('*') {
        let stars = trimmed.chars().take_while(|&c| c == '*').count();
        (trimmed[..stars].to_owned(), false, stars)
    } else if trimmed.starts_with('.') {
        let dots = trimmed.chars().take_while(|&c| c == '.').count();
        (trimmed[..dots].to_owned(), true, dots)
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        if !rest.starts_with(' ') {
            return None;
        }
        ("-".to_owned(), false, 1)
    } else {
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || !trimmed[digits..].starts_with('.') {
            return None;
        }
        (trimmed[..=digits].to_owned(), true, 1)
    };
    let text = trimmed[marker.len()..].strip_prefix(' ')?.trim();
    if text.is_empty() {
        return None;
    }
    Some((
        marker,
        enumerated,
        u32::try_from(depth).unwrap_or(u32::MAX),
        text.to_owned(),
    ))
}

/// `= Title` through `====== Deep`: (marker length, text).
fn heading(line: &str) -> Option<(usize, String)> {
    let equals = line.chars().take_while(|&c| c == '=').count();
    if equals == 0 {
        return None;
    }
    let text = line[equals..].strip_prefix(' ')?.trim();
    if text.is_empty() {
        return None;
    }
    Some((equals, text.to_owned()))
}

/// `image::path[attrs]`: (path, alt).
fn image_macro(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("image::")?;
    let open = rest.find('[')?;
    let close = rest.rfind(']')?;
    if close < open {
        return None;
    }
    let path = rest[..open].trim().to_owned();
    // The first attribute and any later bare attribute join into the alt
    // text; `key=value` attributes are geometry and are not text.
    let alt = rest[open + 1..close]
        .split(',')
        .map(str::trim)
        .filter(|attr| !attr.is_empty() && !attr.contains('='))
        .collect::<Vec<_>>()
        .join(", ");
    Some((path, alt))
}

/// A `[source,lang]` (or bare `[source]`) block attribute line.
fn source_attribute(line: &str) -> Option<Option<String>> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let mut parts = inner.split(',').map(str::trim);
    if parts.next() != Some("source") {
        return None;
    }
    Some(
        parts
            .next()
            .filter(|lang| !lang.is_empty())
            .map(str::to_owned),
    )
}

/// The id an anchor line declares, when the whole line is one anchor.
///
/// AsciiDoc writes `[[id]]` or `[[id,reference text]]` on its own line to
/// name the block below it. The reference text is the phrase a cross
/// reference renders when it has none of its own, which this plane has no
/// slot for and no renderer to use it in; the id is the name, and the name
/// is what an anchor is.
fn anchor_line(line: &str) -> Option<String> {
    anchor_id(line.trim())
}

/// The id inside one `[[...]]` form, or nothing when the text is not one.
fn anchor_id(text: &str) -> Option<String> {
    let inner = text.strip_prefix("[[")?.strip_suffix("]]")?;
    let id = inner.split(',').next()?.trim();
    (!id.is_empty() && !id.contains([' ', '[', ']'])).then(|| id.to_owned())
}

/// Take every inline `[[id]]` out of a paragraph, returning the text
/// without them and one anchor run per removal.
///
/// An anchor names a position, not a run, so its range is empty: it starts
/// and ends where the anchor stood. That is what the source says, and
/// widening it to the word that follows would be this fold guessing at a
/// span the author never wrote.
fn take_anchors(text: &str) -> (String, Vec<pb::InlineSpan>) {
    let mut out = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let mut chars = 0u32;
    let mut rest = text;
    while let Some(at) = rest.find("[[") {
        let (before, tail) = rest.split_at(at);
        out.push_str(before);
        chars += u32::try_from(before.chars().count()).unwrap_or(0);
        match tail
            .find("]]")
            .and_then(|end| anchor_id(&tail[..end + 2]).map(|id| (id, end + 2)))
        {
            Some((id, end)) => {
                spans.push(pb::InlineSpan {
                    range: Some(pb::IntRange {
                        start: chars,
                        end: chars,
                    }),
                    anchor_id: Some(id),
                    ..pb::InlineSpan::default()
                });
                rest = &tail[end..];
            }
            // Not an anchor: `[[` is two ordinary brackets.
            None => {
                out.push_str("[[");
                chars += 2;
                rest = &tail[2..];
            }
        }
    }
    out.push_str(rest);
    (out, spans)
}

/// True for a listing or literal block fence: four or more `-` or `.` bytes.
/// Returns `(delimiter, is_literal)`.
fn fence_delimiter(line: &str) -> Option<(String, bool)> {
    let trimmed = line.trim();
    if trimmed.len() >= 4 && trimmed.bytes().all(|b| b == b'-') {
        Some((trimmed.to_owned(), false))
    } else if trimmed.len() >= 4 && trimmed.bytes().all(|b| b == b'.') {
        Some((trimmed.to_owned(), true))
    } else {
        None
    }
}

/// True for an AsciiDoc comment block delimiter (`////` or more slashes).
fn is_comment_fence(trimmed: &str) -> bool {
    trimmed.len() >= 4 && trimmed.bytes().all(|b| b == b'/')
}

/// True for an AsciiDoc delimited content block marker (`--`, `====`,
/// `****`, `____`, or `++++`).
fn is_content_delimiter(trimmed: &str) -> bool {
    trimmed == "--"
        || (trimmed.len() >= 4
            && (trimmed.bytes().all(|b| b == b'=')
                || trimmed.bytes().all(|b| b == b'*')
                || trimmed.bytes().all(|b| b == b'_')
                || trimmed.bytes().all(|b| b == b'+')))
}

/// Two-line hyphen-underlined level-1 setext section title (`Title\n-----`).
fn setext_title(lines: &[&str], index: usize) -> Option<String> {
    let raw_title = lines.get(index)?.trim_end();
    let underline = lines.get(index + 1)?.trim();
    if underline.is_empty() || !underline.bytes().all(|b| b == b'-') {
        return None;
    }
    let title = raw_title.trim();
    if title.is_empty()
        || title.starts_with(['.', '[', ':'])
        || title.starts_with("//")
        || title == "|==="
        || heading(title).is_some()
        || list_item(raw_title).is_some()
        || image_macro(title).is_some()
        || !title.chars().any(char::is_alphanumeric)
    {
        return None;
    }
    (title.chars().count().abs_diff(underline.len()) <= 1).then(|| title.to_owned())
}

/// An open listing or literal block being captured.
struct Listing {
    language: Option<String>,
    delimiter: String,
    is_literal: bool,
    line: u32,
    lines: Vec<String>,
}

/// The line-machine state of one document.
struct Walk<'w, 'e> {
    emitter: &'w mut Emitter<'e>,
    title_taken: bool,
    /// Lines of the paragraph being accumulated.
    paragraph: Vec<String>,
    /// Where that paragraph started.
    paragraph_line: u32,
    /// A `.Caption` line waiting for the table or image it captions.
    caption: Option<String>,
    /// The language of a `[source,lang]` line waiting for its listing.
    pending_language: Option<String>,
    /// The id a `[[id]]` line declared, waiting for the block it names.
    pending_anchor: Option<String>,
    in_table: bool,
    table_row_index: u32,
    /// The row read last, held until the next row or the end of the table:
    /// a cell runs until the next `|`, so a line with none continues it.
    open_row: Option<(bool, Vec<pb::TableCell>)>,
    /// The list item held open across wrapped lines and inline comments.
    open_list_item: Option<Block>,
    listing: Option<Listing>,
    /// Stack of open delimited content block fences (`--`, `====`, `****`, `____`, `++++`).
    open_content_blocks: Vec<String>,
    /// Active comment-block delimiter (`////`), when inside one.
    comment_delimiter: Option<String>,
}

impl Walk<'_, '_> {
    /// True when at the start of a top-level block outside open structures.
    fn at_top_level_block_start(&self) -> bool {
        self.listing.is_none()
            && !self.in_table
            && self.comment_delimiter.is_none()
            && self.open_content_blocks.is_empty()
            && self.paragraph.is_empty()
            && self.open_list_item.is_none()
    }

    /// Walk normalized source lines by index so two-line titles and matching
    /// closing fences can inspect ahead.
    fn run(&mut self, lines: &[&str]) -> Result<(), ParseError> {
        let mut index = 0usize;
        while index < lines.len() {
            let line_no = u32::try_from(index + 1).unwrap_or(u32::MAX);
            if self.at_top_level_block_start()
                && let Some(title) = setext_title(lines, index)
            {
                self.pending_language = None;
                self.caption = None;
                self.emitter.text_block(Block {
                    label: pb::BlockLabel::SectionHeader,
                    text: title,
                    level: Some(1),
                    source_line: Some(line_no),
                    anchor_id: self.pending_anchor.take(),
                    ..Block::default()
                })?;
                index += 2;
                continue;
            }
            self.line(lines[index], &lines[index + 1..], line_no)?;
            index += 1;
        }
        Ok(())
    }

    fn line(&mut self, line: &str, ahead: &[&str], line_no: u32) -> Result<(), ParseError> {
        let trimmed = line.trim();
        // A listing or literal block swallows everything up to its matching delimiter.
        if let Some(listing) = self.listing.as_mut() {
            if trimmed == listing.delimiter {
                let listing = self.listing.take().expect("just matched");
                return self.emit_listing(listing);
            }
            listing.lines.push(line.to_owned());
            return Ok(());
        }
        if let Some(comment_delim) = self.comment_delimiter.as_deref() {
            if trimmed == comment_delim {
                self.comment_delimiter = None;
            }
            return Ok(());
        }
        if is_comment_fence(trimmed) && ahead.iter().any(|l| l.trim() == trimmed) {
            self.comment_delimiter = Some(trimmed.to_owned());
            return Ok(());
        }
        if let Some((delimiter, is_literal)) = fence_delimiter(line) {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            let language = if is_literal {
                self.pending_language = None;
                None
            } else {
                self.pending_language.take()
            };
            self.listing = Some(Listing {
                language,
                delimiter,
                is_literal,
                line: line_no,
                lines: Vec::new(),
            });
            return Ok(());
        }
        if !self.in_table
            && is_content_delimiter(trimmed)
            && self.handle_content_delimiter(trimmed, ahead)?
        {
            return Ok(());
        }
        if let Some(language) = source_attribute(line) {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            self.pending_language = language;
            return Ok(());
        }
        if let Some(id) = anchor_line(line) {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            self.pending_anchor = Some(id);
            return Ok(());
        }
        if trimmed == "|===" || self.in_table {
            return self.handle_table_line(line, line_no);
        }
        self.line_prose_and_blocks(line, trimmed, line_no)
    }

    /// Consume a closing content block delimiter or open a new one when a
    /// matching delimiter appears later in the document.
    fn handle_content_delimiter(
        &mut self,
        trimmed: &str,
        ahead: &[&str],
    ) -> Result<bool, ParseError> {
        if self
            .open_content_blocks
            .last()
            .is_some_and(|open| open == trimmed)
        {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            self.open_content_blocks.pop();
            self.pending_language = None;
            self.caption = None;
            return Ok(true);
        }
        if ahead.iter().any(|l| l.trim() == trimmed) {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            self.open_content_blocks.push(trimmed.to_owned());
            self.pending_language = None;
            self.caption = None;
            return Ok(true);
        }
        Ok(false)
    }

    /// Handle table start/end delimiters, rows, and multi-line cell continuations.
    fn handle_table_line(&mut self, line: &str, line_no: u32) -> Result<(), ParseError> {
        if line.trim() == "|===" {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            if self.in_table {
                self.flush_row()?;
                self.in_table = false;
                return self.emitter.table_end();
            }
            self.in_table = true;
            self.table_row_index = 0;
            let caption = self.caption.take();
            self.emitter.table_start(Table {
                caption,
                source_line: Some(line_no),
                ..Table::default()
            })?;
            return Ok(());
        }
        if let Some((lead, row)) = table_row(line) {
            self.flush_row()?;
            let is_header = self.table_row_index == 0;
            let cells = self.row_cells(lead, row, is_header);
            self.table_row_index += 1;
            self.open_row = Some((is_header, cells));
            return Ok(());
        }
        let text = line.trim();
        if text.is_empty() {
            return Ok(());
        }
        match self
            .open_row
            .as_mut()
            .and_then(|(_, cells)| cells.last_mut())
        {
            Some(cell) => continue_cell(cell, text),
            None => self.emitter.warn(
                pb::WarningCode::MalformedStructure,
                "text inside a |=== table before its first cell was dropped",
            ),
        }
        Ok(())
    }

    /// Handle attributes, headings, lists, images, captions, and wrapped prose.
    fn line_prose_and_blocks(
        &mut self,
        line: &str,
        trimmed: &str,
        line_no: u32,
    ) -> Result<(), ParseError> {
        if attribute_entry(line).is_some() {
            self.flush_list_item()?;
            return self.flush_paragraph();
        }
        if let Some((equals, text)) = heading(line) {
            return self.emit_atx_heading(equals, text, line_no);
        }
        if let Some((marker, enumerated, depth, text)) = list_item(line) {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            self.open_list_item = Some(Block {
                label: pb::BlockLabel::ListItem,
                text,
                enumerated,
                marker: Some(marker),
                list_depth: Some(depth),
                source_line: Some(line_no),
                anchor_id: self.pending_anchor.take(),
                ..Block::default()
            });
            return Ok(());
        }
        if let Some((path, alt)) = image_macro(line) {
            return self.emit_image(path, alt, line_no);
        }
        if let Some(caption_text) = self.caption_line(line) {
            self.flush_list_item()?;
            self.caption = Some(caption_text);
            return Ok(());
        }
        if trimmed == "+" {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            return Ok(());
        }
        if trimmed.is_empty() {
            self.flush_list_item()?;
            self.flush_paragraph()?;
            return self.flush_orphan_caption(line_no);
        }
        if let Some(item) = self.open_list_item.as_mut() {
            if trimmed.starts_with("//") {
                return Ok(());
            }
            if item.text.ends_with(" +") {
                item.text.truncate(item.text.len() - 2);
                item.text.push('\n');
            } else {
                item.text.push(' ');
            }
            item.text.push_str(trimmed);
            return Ok(());
        }
        if self.paragraph.is_empty() {
            self.paragraph_line = line_no;
        }
        self.paragraph.push(trimmed.to_owned());
        Ok(())
    }

    fn emit_atx_heading(
        &mut self,
        equals: usize,
        text: String,
        line_no: u32,
    ) -> Result<(), ParseError> {
        self.flush_list_item()?;
        self.flush_paragraph()?;
        let (label, level) = if equals == 1 {
            if self.title_taken {
                (pb::BlockLabel::SectionHeader, Some(1))
            } else {
                self.title_taken = true;
                (pb::BlockLabel::Title, None)
            }
        } else {
            // docling's own level rule: `==` is level 1.
            (
                pb::BlockLabel::SectionHeader,
                Some(u32::try_from(equals - 1).unwrap_or(u32::MAX)),
            )
        };
        self.emitter.text_block(Block {
            label,
            text,
            level,
            source_line: Some(line_no),
            anchor_id: self.pending_anchor.take(),
            ..Block::default()
        })
    }

    fn emit_image(&mut self, path: String, alt: String, line_no: u32) -> Result<(), ParseError> {
        self.flush_list_item()?;
        self.flush_paragraph()?;
        let caption = self.caption.take();
        self.emitter.image(Image {
            src: path,
            alt,
            source_line: Some(line_no),
            ..Image::default()
        })?;
        if let Some(caption) = caption {
            self.emitter.text_block(Block {
                label: pb::BlockLabel::Caption,
                text: caption,
                source_line: Some(line_no),
                ..Block::default()
            })?;
        }
        Ok(())
    }

    fn caption_line(&self, line: &str) -> Option<String> {
        if self.caption.is_some() || !self.paragraph.is_empty() {
            return None;
        }
        let text = line.strip_prefix('.')?;
        (!text.starts_with(['.', ' ']) && !text.trim().is_empty()).then(|| text.trim().to_owned())
    }

    fn flush_orphan_caption(&mut self, line_no: u32) -> Result<(), ParseError> {
        if let Some(caption) = self.caption.take() {
            self.emitter.text_block(Block {
                label: pb::BlockLabel::Caption,
                text: caption,
                source_line: Some(line_no.saturating_sub(1)),
                ..Block::default()
            })?;
        }
        Ok(())
    }

    /// Emit the open list item after taking any inline `[[id]]` anchors.
    fn flush_list_item(&mut self) -> Result<(), ParseError> {
        let Some(mut item) = self.open_list_item.take() else {
            return Ok(());
        };
        let (text, spans) = take_anchors(&item.text);
        if text.trim().is_empty() {
            return Ok(());
        }
        item.text = text;
        item.spans = spans;
        self.emitter.text_block(item)
    }

    /// Send the row held open for continuation lines, if there is one.
    fn flush_row(&mut self) -> Result<(), ParseError> {
        match self.open_row.take() {
            Some((is_header, cells)) => self.emitter.table_row(is_header, cells),
            None => Ok(()),
        }
    }

    /// One `|`-delimited row as cells, with each cell's specifier honoured
    /// rather than deleted.
    ///
    /// A specifier sits before the `|` that opens its cell, so it is found
    /// at the end of the fragment that closes the cell before it; the one
    /// exception is a row that opens `|2+|`, where the first fragment is
    /// the specifier itself and no cell precedes it.
    fn row_cells(&self, lead: Option<CellSpec>, row: &str, header_row: bool) -> Vec<pb::TableCell> {
        let mut cells = Vec::new();
        let mut column = 0u32;
        let mut pending: Option<(CellSpec, u32)> = lead.map(|spec| (spec, spec.repeat));
        for fragment in row.split('|') {
            let (text, next) = split_cell_spec(fragment);
            let spec = match pending.as_mut() {
                Some((spec, left)) => {
                    let spec = *spec;
                    *left -= 1;
                    if *left == 0 {
                        pending = None;
                    }
                    spec
                }
                None => CellSpec::default(),
            };
            let mut inline = Inline::default();
            if let Some(mark) = spec.style_mark() {
                inline.open(mark);
                inline.push(text.trim());
                inline.close();
            } else {
                inline.push(text.trim());
            }
            let (text, spans) = inline.take();
            cells.push(pb::TableCell {
                column_index: column,
                text,
                column_span: spec.column_span,
                row_span: spec.row_span,
                is_header: header_row || spec.is_header(),
                spans,
                align: spec.align as i32,
                valign: spec.valign as i32,
                // An AsciiDoc cell is flat text by construction.
                blocks: Vec::new(),
            });
            column = column.saturating_add(spec.column_span);
            if let Some(spec) = next {
                pending = Some((spec, spec.repeat));
            }
        }
        cells
    }

    /// Emit the accumulated paragraph, admonition-labelled when its first
    /// line opens with one of the AsciiDoc admonition markers.
    fn flush_paragraph(&mut self) -> Result<(), ParseError> {
        if self.paragraph.is_empty() {
            return Ok(());
        }
        let mut text = std::mem::take(&mut self.paragraph).join(" ");
        let mut role = String::new();
        let mut admonition = None;
        if let Some((marker, kind)) = ADMONITIONS
            .iter()
            .find(|(marker, _)| text.starts_with(*marker))
        {
            role = "admonition".to_owned();
            // Which of the five it was: matched here since the fold was
            // written, and now kept.
            admonition = Some(*kind);
            text = text[marker.len()..].trim_start().to_owned();
        }
        if text.is_empty() {
            return Ok(());
        }
        // The anchors come out after the admonition marker, so their
        // positions index the text the block actually carries.
        let (text, spans) = take_anchors(&text);
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Paragraph,
            role,
            text,
            source_line: Some(self.paragraph_line),
            spans,
            admonition,
            anchor_id: self.pending_anchor.take(),
            ..Block::default()
        })
    }

    /// A finished (or truncated) listing block as one code block.
    fn emit_listing(&mut self, listing: Listing) -> Result<(), ParseError> {
        let text = listing.lines.join("\n");
        let text = text.trim_matches('\n');
        if text.is_empty() {
            return Ok(());
        }
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Code,
            text: text.to_owned(),
            language: listing.language,
            source_line: Some(listing.line),
            anchor_id: self.pending_anchor.take(),
            ..Block::default()
        })
    }

    /// End of input: everything still open flushes, and a fence that never
    /// closed is said out loud.
    fn finish(&mut self) -> Result<(), ParseError> {
        self.flush_list_item()?;
        self.flush_paragraph()?;
        if let Some(listing) = self.listing.take() {
            let msg = if listing.is_literal {
                "a .... literal block was not closed; its content is kept as code"
            } else {
                "a ---- listing block was not closed; its content is kept as code"
            };
            self.emitter.warn(pb::WarningCode::MalformedStructure, msg);
            self.emit_listing(listing)?;
        }
        if self.in_table {
            self.flush_row()?;
            self.emitter.warn(
                pb::WarningCode::MalformedStructure,
                "a |=== table was not closed",
            );
            self.in_table = false;
            self.emitter.table_end()?;
        }
        if let Some(caption) = self.caption.take() {
            self.emitter.text_block(Block {
                label: pb::BlockLabel::Caption,
                text: caption,
                ..Block::default()
            })?;
        }
        Ok(())
    }
}
