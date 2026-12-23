// SPDX-License-Identifier: Apache-2.0

//! Lists: items, the numbers LaTeX prints for them, and the bibliography.

use std::collections::HashMap;

use crate::parse::{Block, ParseError};
use crate::proto::v1 as pb;
use crate::spans::Inline;

use super::super::flatten::{flatten_into, flatten_nodes};
use super::super::macros::Macros;
use super::super::parser::Node;
use super::{Ctx, Walk, label_key, split_top_level_commas};

/// The counter of each enumerate level; LaTeX allows four levels.
const ENUMERATE_COUNTERS: [&str; 4] = ["enumi", "enumii", "enumiii", "enumiv"];

impl Walk<'_, '_> {
    /// An `itemize` / `enumerate` / `description` body: nodes split on
    /// `\item`, each item's runs flushed as list items.
    pub(super) fn list(
        &mut self,
        body: &[Node],
        enumerated: bool,
        options: Option<&str>,
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let depth = ctx.list.map_or(1, |(_, depth)| depth + 1);
        let (leading, items) = split_list_items(body);
        let numbers = if enumerated {
            Some(self.enumerate_numbers(options, leading, &items))
        } else {
            None
        };
        let marked = numbers
            .as_ref()
            .is_some_and(|numbers| *numbers != (1..).take(numbers.len()).collect::<Vec<i64>>());
        if enumerated {
            self.enumerate_depth += 1;
        }
        let result = (|| {
            for (index, item) in items.iter().enumerate() {
                let marker = marked.then(|| {
                    let number = numbers.as_ref().expect("enumerated numbers")[index];
                    format!("{number}.")
                });
                let item_ctx = Ctx {
                    quote: ctx.quote,
                    list: Some((enumerated, depth)),
                    marker,
                };
                let lead = item.term.map(|term| format!("{}: ", term.trim()));
                if lead.is_some() || !item.nodes.is_empty() {
                    self.nodes_after(&lead.unwrap_or_default(), item.nodes, &item_ctx)?;
                }
            }
            if items.is_empty() && !leading.is_empty() {
                self.nodes(leading, ctx)?;
            }
            Ok(())
        })();
        if enumerated {
            self.enumerate_depth = self.enumerate_depth.saturating_sub(1);
        }
        result
    }

    /// The numbers LaTeX prints for one enumerate, from `start`, `resume`
    /// and `\setcounter` of this level's counter. The source writes 32-bit
    /// numbers; counting on from one in 64 bits cannot overflow.
    fn enumerate_numbers(
        &mut self,
        options: Option<&str>,
        leading: &[Node],
        items: &[ListItem<'_>],
    ) -> Vec<i64> {
        let level = self.enumerate_depth.min(3) as usize;
        let mut counter =
            enumerate_start(options, self.enumerate_last[level], &self.enumerate_series) - 1;
        apply_setcounter(
            leading,
            ENUMERATE_COUNTERS[level],
            &mut counter,
            &self.macros,
        );
        let mut numbers = Vec::with_capacity(items.len());
        for item in items {
            counter += 1;
            numbers.push(counter);
            apply_setcounter(
                item.nodes,
                ENUMERATE_COUNTERS[level],
                &mut counter,
                &self.macros,
            );
        }
        self.enumerate_last[level] = counter;
        for name in enumerate_series(options) {
            self.enumerate_series.insert(name.to_owned(), counter);
        }
        numbers
    }

    /// A `thebibliography` body: one list item per `\bibitem`, its key the
    /// anchor every `\cite` of that entry resolves to rather than a
    /// bracketed prefix on the text.
    pub(super) fn bibliography(&mut self, body: &[Node]) -> Result<(), ParseError> {
        let mut current = Inline::default();
        let mut key: Option<String> = None;
        let mut in_item = false;
        for node in body {
            if !in_item && matches!(node, Node::Group(_)) {
                // The environment's widest-label argument (`{9}`), not an
                // entry.
                continue;
            }
            if let Node::Macro { name, args, .. } = node
                && name == "bibitem"
            {
                if in_item {
                    self.bib_entry(&mut current, key.take())?;
                }
                in_item = true;
                key = label_key(args, &self.macros);
                continue;
            }
            flatten_into(std::slice::from_ref(node), &self.macros, 0, &mut current);
        }
        if in_item {
            self.bib_entry(&mut current, key)?;
        }
        Ok(())
    }

    /// One bibliography entry, anchored by its `\bibitem` key.
    fn bib_entry(&mut self, current: &mut Inline, key: Option<String>) -> Result<(), ParseError> {
        let (text, spans) = current.take();
        if text.is_empty() {
            return Ok(());
        }
        self.emitter.text_block(Block {
            label: pb::BlockLabel::ListItem,
            role: "bibliography".to_owned(),
            text,
            list_depth: Some(1),
            spans,
            anchor_id: key,
            ..Block::default()
        })
    }
}

/// One `\item` of a list, with the optional description term.
struct ListItem<'n> {
    term: Option<&'n str>,
    nodes: &'n [Node],
}

/// Split a list body into the nodes before the first `\item` and the items.
fn split_list_items(body: &[Node]) -> (&[Node], Vec<ListItem<'_>>) {
    let is_item = |node: &Node| matches!(node, Node::Macro { name, .. } if name == "item");
    let first = body.iter().position(is_item).unwrap_or(body.len());
    let (leading, rest) = body.split_at(first);
    let mut items = Vec::new();
    for part in rest.split_inclusive(is_item).skip(1) {
        let ends = part.last().is_some_and(is_item);
        items.push(&part[..part.len() - usize::from(ends)]);
    }
    let terms = rest.iter().filter_map(|node| match node {
        Node::Macro { name, opt, .. } if name == "item" => Some(opt.as_deref()),
        _ => None,
    });
    // An `\item` that ends the body has nothing after it to split off.
    let nodes = items.into_iter().chain(std::iter::repeat(&[][..]));
    let items = terms
        .zip(nodes)
        .map(|(term, nodes)| ListItem { term, nodes })
        .collect();
    (leading, items)
}

/// The enumitem series an enumerate starts (`series=x`) or continues
/// (`resume=x`, `resume*=x`), whose last number later lists resume.
fn enumerate_series(options: Option<&str>) -> Vec<&str> {
    let mut names = Vec::new();
    for entry in split_top_level_commas(options.unwrap_or_default()) {
        if let Some((key, name)) = entry.split_once('=')
            && matches!(key.trim(), "series" | "resume" | "resume*")
        {
            names.push(series_name(name));
        }
    }
    names
}

/// A series name without the blanks and braces around it.
fn series_name(raw: &str) -> &str {
    raw.trim().trim_matches(['{', '}']).trim()
}

/// The first number of an enumerate from enumitem `start` / `resume`.
fn enumerate_start(options: Option<&str>, resume_from: i64, series: &HashMap<String, i64>) -> i64 {
    let mut start = 1;
    let Some(options) = options else {
        return start;
    };
    for entry in split_top_level_commas(options) {
        let entry = entry.trim();
        if entry.eq_ignore_ascii_case("resume") || entry.eq_ignore_ascii_case("resume*") {
            start = resume_from + 1;
        } else if let Some((key, value)) = entry.split_once('=')
            && key.trim().eq_ignore_ascii_case("start")
            && let Some(number) = parse_int(value)
        {
            start = i64::from(number);
        } else if let Some((key, name)) = entry.split_once('=')
            && matches!(key.trim(), "resume" | "resume*")
        {
            start = series.get(series_name(name)).map_or(1, |last| last + 1);
        }
    }
    start
}

/// Apply `\setcounter{counter}{N}` found in `nodes` to `value`. Nested
/// lists keep their own counters and are not descended into.
fn apply_setcounter(nodes: &[Node], counter: &str, value: &mut i64, macros: &Macros) {
    for node in nodes {
        match node {
            Node::Macro { name, args, .. } if name == "setcounter" => {
                let Some(which) = args.first().map(|arg| flatten_nodes(arg, macros)) else {
                    continue;
                };
                if which.trim() != counter {
                    continue;
                }
                if let Some(number) = args
                    .get(1)
                    .map(|arg| flatten_nodes(arg, macros))
                    .and_then(|text| parse_int(&text))
                {
                    *value = i64::from(number);
                }
            }
            Node::Group(inner) => apply_setcounter(inner, counter, value, macros),
            Node::Environment { name, body, .. } => {
                let base = name.trim_end_matches('*');
                if matches!(base, "enumerate" | "itemize" | "description") {
                    continue;
                }
                apply_setcounter(body, counter, value, macros);
            }
            _ => {}
        }
    }
}

/// `text` as an integer, or `None` when it is not a plain integer.
fn parse_int(text: &str) -> Option<i32> {
    let text = text.trim().trim_matches(|c| c == '{' || c == '}').trim();
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}
