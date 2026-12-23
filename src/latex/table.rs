// SPDX-License-Identifier: Apache-2.0

//! LaTeX `tabular` column specification and row builder helpers.

use std::collections::{BTreeMap, HashMap};

use crate::parse::{Emitter, ParseError, Table};
use crate::proto::v1 as pb;
use crate::spans::Inline;
use crate::table_spans::{MAX_CARRIED_SPANS, MAX_COLSPAN, MAX_ROWSPAN};

use super::flatten::{flatten_into, flatten_macro, flatten_nodes};
use super::macros::{
    Macros, scan_balanced_brace, scan_balanced_bracket, skip_ws_and_comments, strip_latex_comments,
    substitute_macro_body,
};
use super::parser::Node;
use super::vocab::{BARE_IGNORED, LONGTABLE_MARKS, ignored_spec, is_table_color, is_table_rule};

/// A table body cut into what the first page prints.
///
/// A `longtable` states the rows it repeats on every page before its own
/// rows, each part closed by a mark. One table on the wire is one page: the
/// first head, the rows, the last foot.
#[derive(Default)]
pub(super) struct TableParts<'n> {
    spec: Option<&'n [Node]>,
    pub(super) head: &'n [Node],
    /// The head of later pages, when the first page has one of its own with
    /// no row in it: the columns would go unnamed without this one. Only its
    /// rows of several cells name columns; one that spans the page says
    /// "continued".
    pub(super) columns_only: &'n [Node],
    pub(super) rows: &'n [Node],
    pub(super) foot: &'n [Node],
}

impl<'n> TableParts<'n> {
    pub(super) fn of(body: &'n [Node]) -> Self {
        let mut parts = Self::default();
        let mut rest = body;
        if let Some(at) = body.iter().position(|node| !is_blank(node))
            && let Node::Group(spec) = &body[at]
        {
            parts.spec = Some(spec);
            rest = &body[at + 1..];
        }
        let [mut first_head, mut head, mut foot, mut last_foot] = [None; 4];
        while let Some((at, name)) = rest.iter().enumerate().find_map(|(at, node)| match node {
            Node::Macro { name, .. } if LONGTABLE_MARKS.contains(&name.as_str()) => {
                Some((at, name.as_str()))
            }
            _ => None,
        }) {
            let part = Some(&rest[..at]);
            match name {
                "endfirsthead" => first_head = part,
                "endhead" => head = part,
                "endfoot" => foot = part,
                _ => last_foot = part,
            }
            rest = &rest[at + 1..];
        }
        parts.rows = rest;
        parts.head = first_head.or(head).unwrap_or_default();
        if first_head.is_some_and(|first| !first.iter().any(is_in_a_row)) {
            parts.columns_only = head.unwrap_or_default();
        }
        parts.foot = last_foot.or(foot).unwrap_or_default();
        parts
    }
}

fn is_blank(node: &Node) -> bool {
    matches!(node, Node::Text(text) if text.trim().is_empty())
}

/// True for a node that stands in a row, unlike a caption or a rule.
fn is_in_a_row(node: &Node) -> bool {
    match node {
        Node::Macro { name, .. } => {
            !matches!(
                name.as_str(),
                "caption" | "captionof" | "label" | "\\" | "tabularnewline"
            ) && !is_table_rule(name)
                && !is_table_color(name)
                && ignored_spec(name).is_none()
                && !BARE_IGNORED.contains(&name.as_str())
        }
        _ => !is_blank(node),
    }
}

/// Emit the `TableStart`, `TableRow`, and `TableEnd` events of one table.
/// `table` carries what the float around it knows: caption and anchor.
pub(super) fn emit_tabular(
    emitter: &mut Emitter<'_>,
    macros: &Macros,
    mut table: Table,
    parts: &TableParts<'_>,
) -> Result<(), ParseError> {
    table.columns = parts
        .spec
        .map(|spec| column_specs(spec, macros))
        .unwrap_or_default();
    let one_column = table.columns.len() == 1;
    emitter.table_start(table)?;
    let mut grid = GridBuilder::default();
    read_rows(macros, &mut grid, parts.head);
    grid.end_row(false);
    for row in parts.columns_only.split_inclusive(is_row_end) {
        if one_column || row.iter().any(|node| parts_cells(node, macros)) {
            read_rows(macros, &mut grid, row);
        }
    }
    grid.end_row(false);
    let head_rows = grid.rows.len();
    for rows in [parts.rows, parts.foot] {
        read_rows(macros, &mut grid, rows);
        grid.end_row(false);
    }
    // A row without cells of its own is said by the index it takes, and the
    // ones that end the table by the spans that reach them.
    for (row, cells) in grid.finish().into_iter().enumerate() {
        if !cells.is_empty() {
            let index = u32::try_from(row).unwrap_or(u32::MAX);
            emitter.table_row_at(index, row < head_rows, cells)?;
        }
    }
    emitter.table_end()
}

fn is_row_end(node: &Node) -> bool {
    matches!(node, Node::Macro { name, .. } if matches!(name.as_str(), "\\" | "tabularnewline"))
}

/// True for what stands between two cells, or for a macro that may hold it.
fn parts_cells(node: &Node, macros: &Macros) -> bool {
    match node {
        Node::Cells(_) => true,
        Node::Macro { name, .. } => macros.overrides(name),
        _ => false,
    }
}

/// Read the cells of `nodes` into `grid`.
fn read_rows(macros: &Macros, grid: &mut GridBuilder, nodes: &[Node]) {
    for node in nodes {
        match node {
            Node::Cells(cells) => {
                for (at, text) in cells.split('&').enumerate() {
                    if at > 0 {
                        grid.finish_cell();
                    }
                    grid.cell.push(text);
                }
            }
            Node::Text(text) => grid.cell.push(text),
            Node::Macro {
                name,
                opt,
                opt2,
                args,
                raw_args,
                ..
            } => match name.as_str() {
                _ if macros.overrides(name) => {
                    // The definition may hold tabs and row ends.
                    if let Some(expanded) = macros.enter_expansion(name, raw_args) {
                        let inner = macros.parse_expansion(&expanded);
                        read_rows(macros, grid, &inner);
                        macros.exit_expansion(name);
                    }
                }
                "\\" | "tabularnewline" => grid.end_row(true),
                "multicolumn" | "multirow" => grid.apply_span(name, args, macros),
                _ => flatten_macro(
                    name,
                    opt.as_deref(),
                    opt2.as_deref(),
                    args,
                    raw_args,
                    macros,
                    0,
                    &mut grid.cell,
                ),
            },
            other => {
                flatten_into(std::slice::from_ref(other), macros, 0, &mut grid.cell);
            }
        }
    }
}

/// The column types a document declares with `\newcolumntype`: the letter or
/// sign, how many arguments it takes, and the preamble it stands for.
pub(super) type ColumnTypes = HashMap<char, (u8, String)>;

/// Collect the `\newcolumntype{X}[n]{preamble}` declarations of `text`.
pub(super) fn collect_column_types(text: &str) -> ColumnTypes {
    const KEYWORD: &str = "\\newcolumntype";
    let mut types = ColumnTypes::new();
    let mut rest = text;
    while let Some(hit) = rest.find(KEYWORD) {
        rest = &rest[hit + KEYWORD.len()..];
        let mut after = rest.trim_start();
        let Some(name) = next_group(&mut after) else {
            if after.starts_with('{') {
                // Unbalanced to the end of the input; so is every later one.
                break;
            }
            continue;
        };
        rest = after;
        let mut count = 0;
        if let Some((number, tail)) = scan_balanced_bracket(after.trim_start()) {
            count = number.trim().parse().unwrap_or(0);
            after = tail;
        }
        let after = &mut skip_ws_and_comments(after);
        let mut letters = name.trim().chars();
        if let (Some(letter), None) = (letters.next(), letters.next())
            && after.starts_with('{')
        {
            let Some(preamble) = next_group(after) else {
                break;
            };
            types.insert(letter, (count, strip_latex_comments(preamble)));
            rest = after;
        }
    }
    types
}

/// The column geometry a `tabular` preamble declares, one entry per
/// column. Rules (`|`), spacing (`@{...}`) and cell decorators (`>{...}`)
/// are not columns and are skipped. A type the document declares is read as
/// the preamble it stands for, which may hold several columns or none. Any
/// other letter is a column, since packages (`X`, `L`, `S`) define theirs.
pub(super) fn column_specs(spec: &[Node], macros: &Macros) -> Vec<pb::ColumnSpec> {
    let mut reader = PreambleReader {
        macros,
        aligned: None,
        expansions: MAX_PREAMBLE_EXPANSIONS,
        depth: 0,
        columns: Vec::new(),
    };
    reader.read(&spec_text(spec));
    reader.columns
}

/// The most columns a `*{n}{...}` may repeat a table to.
const MAX_REPEATED_COLUMNS: usize = MAX_COLSPAN as usize;

/// How many declared column types one preamble may expand.
const MAX_PREAMBLE_EXPANSIONS: usize = MAX_REPEATED_COLUMNS;

/// How deep column types may expand to each other.
const MAX_PREAMBLE_DEPTH: usize = 16;

/// The longest preamble one column type may expand to.
const MAX_PREAMBLE_BYTES: usize = 4096;

struct PreambleReader<'m> {
    macros: &'m Macros,
    /// What a `>{\raggedright}` makes of the next column.
    aligned: Option<pb::Alignment>,
    expansions: usize,
    depth: usize,
    columns: Vec<pb::ColumnSpec>,
}

impl PreambleReader<'_> {
    fn read(&mut self, mut text: &str) {
        while let Some(c) = text.chars().next() {
            if self.depth > 0 && self.columns.len() >= MAX_REPEATED_COLUMNS {
                return;
            }
            let from_here = text;
            text = &text[c.len_utf8()..];
            if self.expand(c, &mut text) {
                continue;
            }
            match c {
                '>' => {
                    let decorator = next_group(&mut text).unwrap_or_default();
                    self.aligned = alignment_in(decorator).or(self.aligned);
                }
                '@' | '<' | '!' => {
                    next_group(&mut text);
                }
                '*' => {
                    let count = next_group(&mut text).and_then(|n| n.trim().parse::<usize>().ok());
                    let outer = std::mem::take(&mut self.columns);
                    let aligned = self.aligned.take();
                    self.read(next_group(&mut text).unwrap_or_default());
                    let once = std::mem::replace(&mut self.columns, outer);
                    let room = MAX_REPEATED_COLUMNS.saturating_sub(self.columns.len());
                    let wanted = count.unwrap_or(1).saturating_mul(once.len());
                    let kept = wanted.min(room.max(once.len()));
                    self.columns.extend(once.iter().cycle().take(kept).cloned());
                    // A `>{..}` before it is for the first of them only.
                    let first = self.columns.len() - kept;
                    if let (Some(align), Some(column)) = (aligned, self.columns.get_mut(first)) {
                        column.align = align as i32;
                    }
                }
                // An option (`S[table-format=2.1]`) or a length macro.
                '[' => text = text.split_once(']').map_or("", |(_, tail)| tail),
                '\\' => text = text.trim_start_matches(|c: char| c.is_ascii_alphabetic()),
                // An argument of something that is no column.
                '{' => {
                    text = from_here;
                    if next_group(&mut text).is_none() {
                        text = "";
                    }
                }
                // `V{3}` is a rule so many times as thick.
                'V' if starts_with_number(text) => {
                    next_group(&mut text);
                }
                c if c.is_ascii_alphabetic() => {
                    let mut column = column(c, &mut text);
                    if let Some(align) = self.aligned.take() {
                        column.align = align as i32;
                    }
                    self.columns.push(column);
                }
                _ => {}
            }
        }
    }

    /// Read what a type of the document stands for; false when `c` is none.
    fn expand(&mut self, c: char, text: &mut &str) -> bool {
        let macros = self.macros;
        let Some((count, preamble)) = macros.columns.get(&c) else {
            return false;
        };
        if self.expansions == 0 || self.depth >= MAX_PREAMBLE_DEPTH {
            return false;
        }
        let arguments: Vec<String> = (0..*count)
            .map_while(|_| next_group(text).map(str::to_owned))
            .collect();
        // No longer than this, so that nothing long is put together first.
        let longest = arguments.iter().map(String::len).max().unwrap_or(0);
        let bound = longest
            .saturating_mul(preamble.matches('#').count())
            .saturating_add(preamble.len());
        // The tables of a document share what its macros may expand to.
        if bound > MAX_PREAMBLE_BYTES || !macros.spend(bound.max(1)) {
            self.expansions = 0;
            return false;
        }
        let expanded = substitute_macro_body(preamble, &arguments);
        self.expansions -= 1;
        self.depth += 1;
        self.read(&expanded);
        self.depth -= 1;
        true
    }
}

/// How the text of a column is set that `decorator` opens.
fn alignment_in(decorator: &str) -> Option<pb::Alignment> {
    decorator.split('\\').skip(1).find_map(|part| {
        let letters = part.bytes().take_while(u8::is_ascii_alphabetic).count();
        match &part[..letters] {
            "raggedright" | "RaggedRight" => Some(pb::Alignment::Left),
            "centering" | "Centering" => Some(pb::Alignment::Center),
            "raggedleft" | "RaggedLeft" => Some(pb::Alignment::Right),
            "justifying" => Some(pb::Alignment::Justify),
            _ => None,
        }
    })
}

/// True for a group that holds a number and no unit.
fn starts_with_number(mut text: &str) -> bool {
    next_group(&mut text).is_some_and(|inner| inner.trim().parse::<f32>().is_ok())
}

/// The column a letter declares, with the groups behind it.
fn column(letter: char, text: &mut &str) -> pb::ColumnSpec {
    let mut letter = letter;
    let width = match letter {
        'p' | 'm' | 'b' => next_group(text),
        // `w{c}{2cm}`: the alignment, then the width.
        'w' | 'W' => {
            let align = next_group(text).and_then(|align| align.trim().chars().next());
            letter = align.unwrap_or(letter);
            next_group(text)
        }
        // `D{.}{,}{2}`: separators and digits.
        'D' => {
            while next_group(text).is_some() {}
            None
        }
        _ => {
            let width = next_group(text);
            while next_group(text).is_some() {}
            width
        }
    };
    let align = match letter {
        'l' | 'L' => pb::Alignment::Left,
        'c' | 'C' => pb::Alignment::Center,
        'r' | 'R' => pb::Alignment::Right,
        'p' | 'm' | 'b' | 'X' | 'J' => pb::Alignment::Justify,
        _ => pb::Alignment::Unspecified,
    };
    pb::ColumnSpec {
        align: align as i32,
        valign: match letter {
            'm' => pb::Alignment::Middle as i32,
            'b' => pb::Alignment::Bottom as i32,
            'p' => pb::Alignment::Top as i32,
            _ => pb::Alignment::Unspecified as i32,
        },
        width: width.filter(|width| !width.is_empty()).map(str::to_owned),
    }
}

/// Take the `{...}` at the start of `text`, blanks before it aside.
fn next_group<'t>(text: &mut &'t str) -> Option<&'t str> {
    let (inner, tail) = scan_balanced_brace(text.trim_start())?;
    *text = tail;
    Some(inner)
}

fn spec_text(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Group(inner) => {
                out.push('{');
                out.push_str(&spec_text(inner));
                out.push('}');
            }
            Node::Macro { name, .. } => {
                out.push('\\');
                out.push_str(name);
            }
            // `>{$}c<{$}` reads as a formula from one group to the next.
            Node::Math { text, .. } => {
                out.push('$');
                out.push_str(text);
                out.push('$');
            }
            Node::Cells(cells) => out.extend(cells.split('&')),
            Node::Environment { .. } => {}
        }
    }
    out
}

/// The rows of one table, the last of them being assembled.
#[derive(Default)]
struct GridBuilder {
    cell: Inline,
    /// Columns and rows the current cell spans; zero when it says nothing.
    spans: (u32, u32),
    column: u32,
    cells: Vec<pb::TableCell>,
    rows: Vec<Vec<pb::TableCell>>,
    /// Cells ended in this row, placeholders included.
    ended: u32,
    /// Cells that span down past their own row, by the first column they
    /// cover. No two cover the same column.
    lanes: BTreeMap<u32, Lane>,
    /// The first row at which one of them has ended.
    next_end: usize,
}

/// A cell that spans down over later rows.
struct Lane {
    /// One past the last column covered.
    end: u32,
    /// First row no longer covered.
    until: usize,
    /// Where the cell is: row, and place in the row.
    cell: (usize, usize),
}

impl GridBuilder {
    /// Read a `\multicolumn` or `\multirow`, one inside the other included.
    fn apply_span(&mut self, name: &str, args: &[Vec<Node>], macros: &Macros) {
        let count = args
            .first()
            .map(|arg| flatten_nodes(arg, macros))
            .and_then(|count| count.trim().parse::<u32>().ok())
            .unwrap_or(1);
        if name == "multicolumn" {
            self.spans.0 = count.clamp(1, MAX_COLSPAN);
        } else {
            self.spans.1 = count.clamp(1, MAX_ROWSPAN);
        }
        for node in args.get(2).map(Vec::as_slice).unwrap_or_default() {
            match node {
                Node::Macro { name, args, .. }
                    if matches!(name.as_str(), "multicolumn" | "multirow")
                        && !macros.overrides(name) =>
                {
                    self.apply_span(name, args, macros);
                }
                _ => flatten_into(std::slice::from_ref(node), macros, 0, &mut self.cell),
            }
        }
    }

    fn finish_cell(&mut self) {
        let column_span = self.spans.0.max(1);
        let row_span = self.spans.1.max(1);
        self.spans = (0, 0);
        self.ended += 1;
        let (text, spans) = self.cell.take();
        let start = self.column;
        let end = start.saturating_add(column_span);
        self.column = end;
        let row = self.rows.len();
        if text.is_empty() && row_span == 1 && self.is_covered(start, end) {
            // LaTeX has the author write an empty cell under a `\multirow`.
            // The cell above already fills that place.
            return;
        }
        // A cell with text under a `\multirow` that states too many rows
        // prints where it stands, so the cell above ends before it.
        while let Some((&at, lane)) = self.lanes.range(..end).next_back()
            && lane.end > start
        {
            let (above, place) = lane.cell;
            self.rows[above][place].row_span = u32::try_from(row - above).unwrap_or(1);
            self.lanes.remove(&at);
        }
        if row_span > 1 && self.lanes.len() < MAX_CARRIED_SPANS {
            let until = row + row_span as usize;
            if self.lanes.is_empty() || until < self.next_end {
                self.next_end = until;
            }
            let cell = (row, self.cells.len());
            self.lanes.insert(start, Lane { end, until, cell });
        }
        self.cells.push(pb::TableCell {
            column_index: start,
            text,
            column_span,
            row_span,
            is_header: false,
            spans,
            ..pb::TableCell::default()
        });
    }

    /// True when cells of earlier rows cover every column of `start..end`.
    fn is_covered(&self, start: u32, end: u32) -> bool {
        let mut at = start;
        while at < end {
            let Some((_, lane)) = self.lanes.range(..=at).next_back() else {
                return false;
            };
            if lane.end <= at {
                return false;
            }
            at = lane.end;
        }
        true
    }

    /// End the row. What follows the last row end is rules and blanks, not
    /// one more row. A row end with nothing before it is a row only where a
    /// cell above reaches it.
    fn end_row(&mut self, written: bool) {
        if !self.cell.is_empty() || self.ended > 0 || self.spans != (0, 0) {
            self.finish_cell();
        }
        let covered = self.ended > 0 || (written && !self.lanes.is_empty());
        self.column = 0;
        self.ended = 0;
        if self.cells.is_empty() && !covered {
            return;
        }
        self.rows.push(std::mem::take(&mut self.cells));
        let row = self.rows.len();
        if self.next_end <= row {
            self.lanes.retain(|_, lane| lane.until > row);
            let ends = self.lanes.values().map(|lane| lane.until);
            self.next_end = ends.min().unwrap_or(0);
        }
    }

    /// The rows of the table. No span leaves it.
    fn finish(self) -> Vec<Vec<pb::TableCell>> {
        let mut rows = self.rows;
        let count = rows.len();
        for (row, cells) in rows.iter_mut().enumerate() {
            let left = u32::try_from(count - row).unwrap_or(u32::MAX);
            for cell in cells {
                cell.row_span = cell.row_span.min(left);
            }
        }
        rows
    }
}
