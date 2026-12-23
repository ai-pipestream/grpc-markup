// SPDX-License-Identifier: Apache-2.0

//! What a part of the document holds, summed up once while it is parsed.
//!
//! The walk asks at every level of nested environments whether a caption, a
//! picture or a table is somewhere below. Each macro and environment carries
//! the answer, so no level has to look through the levels under it again.

use std::collections::HashMap;

use super::macros::{CustomMacro, MAX_MACRO_DEPTH, skip_ws_and_comments};
use super::parser::Node;
use super::vocab::{HEADINGS, SUB_FLOATS, TABULAR_ENVS, is_picture};

/// A set of the things a node can hold, itself included.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Shows(u8);

impl Shows {
    /// A `\caption` or a `\captionof`.
    pub(super) const CAPTION: Self = Self(1);
    /// A picture file.
    pub(super) const PICTURE: Self = Self(1 << 1);
    /// A `tabular` or one of its siblings.
    pub(super) const TABLE: Self = Self(1 << 2);
    /// Anything that makes a block of its own, so the text around it cannot
    /// be read as one run.
    pub(super) const BLOCK: Self = Self(1 << 3);

    /// An argument of the macro whose definition this is stands outside of
    /// the tables in it.
    const OPEN: Self = Self(1 << 4);

    fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(super) fn has(self, what: Self) -> bool {
        self.0 & what.0 != 0
    }

    /// A picture or a table.
    pub(super) fn has_item(self) -> bool {
        self.has(Self::PICTURE) || self.has(Self::TABLE)
    }

    /// What a macro call holds.
    pub(super) fn in_macro(name: &str, args: &[Vec<Node>]) -> Self {
        let own = if matches!(name, "caption" | "captionof") {
            Self::CAPTION.with(Self::BLOCK)
        } else if is_picture(name) {
            Self::PICTURE.with(Self::BLOCK)
        } else if matches!(name, "title" | "author")
            || SUB_FLOATS.contains(&name)
            || HEADINGS.iter().any(|(heading, _)| *heading == name)
        {
            Self::BLOCK
        } else {
            Self::default()
        };
        args.iter().fold(own, |all, arg| all.with(Self::of(arg)))
    }

    /// What an environment holds.
    pub(super) fn in_environment(name: &str, body: &[Node]) -> Self {
        let inner = Self::of(body);
        if TABULAR_ENVS.contains(&name.trim_end_matches('*')) {
            // A picture in a cell makes no block, so a caption that waits for
            // one would name nothing: it is the caption of the table.
            inner.seen_from(1).with(Self::TABLE).with(Self::BLOCK)
        } else {
            inner.with(Self::BLOCK)
        }
    }

    /// What a list of nodes holds.
    pub(super) fn of(nodes: &[Node]) -> Self {
        nodes.iter().fold(Self::default(), |all, node| match node {
            Node::Group(inner) => all.with(Self::of(inner)),
            Node::Macro { shows, .. } | Node::Environment { shows, .. } => all.with(*shows),
            Node::Text(_) | Node::Tab | Node::Math { .. } => all,
        })
    }

    /// The pictures and the tables that `source` makes once the macros of the
    /// document in it are expanded. A picture in a table makes no block.
    pub(super) fn in_source(source: &str, macros: &HashMap<String, CustomMacro>) -> Self {
        let mut all = Self::default();
        let mut tables = 0usize;
        let mut rest = source;
        while let Some(at) = rest.find(['\\', '%', '#']) {
            if rest[at..].starts_with('#') {
                if tables == 0 {
                    all = all.with(Self::OPEN);
                }
                rest = &rest[at + 1..];
                continue;
            }
            if rest[at..].starts_with('%') {
                rest = skip_ws_and_comments(&rest[at..]);
                continue;
            }
            rest = &rest[at + 1..];
            let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
            if letters == 0 {
                // `\\` and `\%` are macros of one character.
                rest = rest
                    .char_indices()
                    .nth(1)
                    .map_or("", |(end, _)| &rest[end..]);
                continue;
            }
            let (name, tail) = rest.split_at(letters);
            rest = tail;
            if let Some(spec) = macros.get(name) {
                all = all.with(spec.shows.closed().seen_from(tables));
            } else if is_picture(name) {
                all = all.with(Self::PICTURE.seen_from(tables));
            } else if matches!(name, "begin" | "end") && names_a_table(tail) {
                all = all.with(Self::TABLE);
                tables = if name == "begin" {
                    tables + 1
                } else {
                    tables.saturating_sub(1)
                };
            }
        }
        all
    }

    /// What is left of it inside so many tables.
    fn seen_from(self, tables: usize) -> Self {
        if tables == 0 {
            self
        } else {
            Self(self.0 & !Self::PICTURE.0)
        }
    }

    /// The same without what is said of the arguments.
    fn closed(self) -> Self {
        Self(self.0 & !Self::OPEN.0)
    }

    /// What a call of a macro of the document holds: what the definition
    /// makes and what its arguments do.
    pub(super) fn in_custom(
        spec: &CustomMacro,
        arguments: &[String],
        macros: &HashMap<String, CustomMacro>,
    ) -> Self {
        let tables = usize::from(!spec.shows.has(Self::OPEN));
        arguments.iter().fold(spec.shows.closed(), |all, argument| {
            let shown = Self::in_source(argument, macros).closed();
            all.with(shown.seen_from(tables))
        })
    }

    /// True when `what` is somewhere in `nodes`.
    pub(super) fn any(nodes: &[Node], what: Self) -> bool {
        nodes.iter().any(|node| match node {
            Node::Group(inner) => Self::any(inner, what),
            Node::Macro { shows, .. } | Node::Environment { shows, .. } => shows.has(what),
            Node::Text(_) | Node::Tab | Node::Math { .. } => false,
        })
    }
}

/// True when `tail`, what follows `\begin` or `\end`, names a table.
fn names_a_table(tail: &str) -> bool {
    tail.trim_start()
        .strip_prefix('{')
        .and_then(|name| name.split_once('}'))
        .is_some_and(|(name, _)| TABULAR_ENVS.contains(&name.trim().trim_end_matches('*')))
}

/// Say of every macro of the document which pictures and tables a call of it
/// makes. A definition can use others, so each round looks one deeper, as
/// deep as calls are expanded.
pub(super) fn sum_up_definitions(macros: &mut HashMap<String, CustomMacro>) {
    for _ in 0..MAX_MACRO_DEPTH {
        let found: Vec<(String, Shows)> = macros
            .iter()
            .map(|(name, spec)| (name, spec, Shows::in_source(&spec.body, macros)))
            .filter(|(_, spec, shows)| spec.shows != *shows)
            .map(|(name, _, shows)| (name.clone(), shows))
            .collect();
        if found.is_empty() {
            return;
        }
        for (name, shows) in found {
            if let Some(spec) = macros.get_mut(&name) {
                spec.shows = shows;
            }
        }
    }
}
