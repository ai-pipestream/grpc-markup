// SPDX-License-Identifier: Apache-2.0

//! AsciiDoc table row and cell specifier helpers.

use crate::proto::v1 as pb;
use crate::spans::Mark;

/// One table row: the specifier of its first cell, when the line opens
/// with one, and everything after the `|` that starts that cell.
///
/// `|Name |Role` is a row with no leading specifier; `2+^|Spanning` is a
/// row whose first cell spans two columns. A line with no `|` at all is
/// layout between rows, not a row.
pub(super) fn table_row(line: &str) -> Option<(Option<CellSpec>, &str)> {
    let pipe = line.find('|')?;
    let head = line[..pipe].trim();
    let lead = if head.is_empty() {
        None
    } else {
        Some(parse_cell_spec(head)?)
    };
    Some((lead, &line[pipe + 1..]))
}

/// Append a continuation line to a cell, a space apart. A style run that
/// reached the end of the cell's text reaches the end of the continuation
/// too: the specifier styled the whole cell, not its first line.
pub(super) fn continue_cell(cell: &mut pb::TableCell, text: &str) {
    let before = u32::try_from(cell.text.chars().count()).unwrap_or(u32::MAX);
    if !cell.text.is_empty() {
        cell.text.push(' ');
    }
    cell.text.push_str(text);
    let after = u32::try_from(cell.text.chars().count()).unwrap_or(u32::MAX);
    for span in &mut cell.spans {
        if let Some(range) = span.range.as_mut()
            && range.end == before
        {
            range.end = after;
        }
    }
}

/// One AsciiDoc cell specifier, parsed rather than deleted.
///
/// The grammar the fold already recognized: a duplication factor (`3*`), a
/// span factor (`2+`, `2.3+` for columns and rows), an alignment (`<`, `^`,
/// `>`, and the same three after a `.` for the vertical one) and one style
/// letter. Every part of it lands on the cell now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CellSpec {
    /// How many following cells this specifier applies to.
    pub(super) repeat: u32,
    pub(super) column_span: u32,
    pub(super) row_span: u32,
    pub(super) align: pb::Alignment,
    pub(super) valign: pb::Alignment,
    /// The style letter, when the specifier names one.
    pub(super) style: Option<char>,
}

impl Default for CellSpec {
    fn default() -> Self {
        Self {
            repeat: 1,
            column_span: 1,
            row_span: 1,
            align: pb::Alignment::Unspecified,
            valign: pb::Alignment::Unspecified,
            style: None,
        }
    }
}

impl CellSpec {
    /// True when the style letter marks the cell as a header.
    pub(super) const fn is_header(self) -> bool {
        matches!(self.style, Some('h'))
    }

    /// The run the style letter puts over the whole cell text, if any.
    pub(super) fn style_mark(self) -> Option<Mark> {
        match self.style? {
            'e' => Some(Mark::style(pb::SpanStyle::Italic)),
            's' => Some(Mark::style(pb::SpanStyle::Bold)),
            'm' | 'l' => Some(Mark::style(pb::SpanStyle::Code)),
            _ => None,
        }
    }
}

/// Split a row fragment into the text of the cell it closes and the
/// specifier of the cell it opens.
///
/// A specifier sits immediately before the `|` that starts its cell, which
/// is why it is found at the *end* of the previous fragment: only when it
/// stands alone as the last whitespace-separated token.
pub(super) fn split_cell_spec(text: &str) -> (&str, Option<CellSpec>) {
    let trimmed = text.trim_end();
    // The token starts after the last whitespace character, which may be
    // more than one byte long (a no-break space is two).
    let token_start = trimmed
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(at, c)| at + c.len_utf8());
    let token = &trimmed[token_start..];
    match (!token.is_empty())
        .then(|| parse_cell_spec(token))
        .flatten()
    {
        Some(spec) => (trimmed[..token_start].trim_end(), Some(spec)),
        None => (trimmed, None),
    }
}

/// The cell-specifier grammar, or `None` when the token is ordinary text.
fn parse_cell_spec(token: &str) -> Option<CellSpec> {
    let mut spec = CellSpec::default();
    let mut rest = token;
    let mut saw_factor = false;
    // (digits[.digits][*+])*
    loop {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 {
            break;
        }
        let first: u32 = rest[..digits].parse().ok()?;
        let mut second = None;
        let mut after = &rest[digits..];
        if let Some(stripped) = after.strip_prefix('.') {
            let fraction = stripped.chars().take_while(char::is_ascii_digit).count();
            if fraction == 0 {
                return None;
            }
            second = stripped[..fraction].parse::<u32>().ok();
            after = &stripped[fraction..];
        }
        match after.chars().next() {
            // `2+` spans columns; `2.3+` spans columns and rows.
            Some('+') => {
                spec.column_span = first.max(1);
                spec.row_span = second.unwrap_or(1).max(1);
            }
            // `3*` applies this specifier to the next three cells.
            Some('*') => spec.repeat = first.max(1),
            _ => return None,
        }
        saw_factor = true;
        rest = &after[1..];
    }
    let horizontal = |c: char| match c {
        '<' => pb::Alignment::Left,
        '^' => pb::Alignment::Center,
        _ => pb::Alignment::Right,
    };
    let mut saw_alignment = false;
    if let Some(first) = rest.chars().next().filter(|c| "<^>".contains(*c)) {
        spec.align = horizontal(first);
        saw_alignment = true;
        rest = &rest[1..];
    }
    if let Some(stripped) = rest.strip_prefix('.') {
        let vertical = stripped.chars().next().filter(|c| "<^>".contains(*c))?;
        spec.valign = match vertical {
            '<' => pb::Alignment::Top,
            '^' => pb::Alignment::Middle,
            _ => pb::Alignment::Bottom,
        };
        saw_alignment = true;
        rest = &stripped[1..];
    }
    let mut saw_style = false;
    if let Some(style) = rest.chars().next().filter(|c| "adehlms".contains(*c)) {
        spec.style = Some(style);
        saw_style = true;
        rest = &rest[1..];
    }
    // The token has to be a specifier and nothing else, and it has to say
    // something: a bare `h|` is the header-cell style, but a token that
    // matched no part of the grammar is prose.
    if !rest.is_empty() || !(saw_factor || saw_alignment || saw_style) {
        return None;
    }
    Some(spec)
}
