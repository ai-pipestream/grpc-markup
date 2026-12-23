// SPDX-License-Identifier: Apache-2.0

//! What a part of the document holds, summed up once while it is parsed.
//!
//! The walk asks at every level of nested environments whether a caption, a
//! picture or a table is somewhere below. Each macro and environment carries
//! the answer, so no level has to look through the levels under it again.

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

    /// A call of a macro of the document, which can make any of them.
    pub(super) const CUSTOM: Self = Self(1 << 4);
    /// A caption without a number, `\caption*`.
    pub(super) const STARRED: Self = Self(1 << 5);

    pub(super) fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(super) fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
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
            inner
                .without(Self::PICTURE)
                .with(Self::TABLE)
                .with(Self::BLOCK)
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

    /// True when `what` is somewhere in `nodes`.
    pub(super) fn any(nodes: &[Node], what: Self) -> bool {
        nodes.iter().any(|node| match node {
            Node::Group(inner) => Self::any(inner, what),
            Node::Macro { shows, .. } | Node::Environment { shows, .. } => shows.has(what),
            Node::Text(_) | Node::Tab | Node::Math { .. } => false,
        })
    }
}
