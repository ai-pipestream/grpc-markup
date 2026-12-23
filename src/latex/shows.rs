// SPDX-License-Identifier: Apache-2.0

//! What a part of the document holds, summed up once while it is parsed.
//!
//! The walk asks at every level of nested environments whether a caption, a
//! picture or a table is somewhere below. Each macro and environment carries
//! the answer, so no level has to look through the levels under it again.

use super::parser::Node;
use super::vocab::{
    FloatScope, HEADINGS, SUB_FLOATS, TABULAR_ENVS, float_env, is_picture, is_structural,
};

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
    /// A caption in a box environment, which can be that of the box alone.
    pub(super) const BOXED: Self = Self(1 << 6);
    /// A picture or a table.
    const ITEM: Self = Self(Self::PICTURE.0 | Self::TABLE.0);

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
        self.has(Self::ITEM)
    }

    /// What a macro call holds.
    pub(super) fn in_macro(name: &str, args: &[Vec<Node>]) -> Self {
        let own = if matches!(name, "caption" | "captionof") {
            Self::CAPTION.with(Self::BLOCK)
        } else if is_picture(name) {
            // One without a file makes no block.
            if args.last().is_some_and(|file| !is_blank(file)) {
                Self::PICTURE.with(Self::BLOCK)
            } else {
                Self::BLOCK
            }
        } else if matches!(name, "title" | "author")
            || SUB_FLOATS.contains(&name)
            || HEADINGS.iter().any(|(heading, _)| *heading == name)
        {
            Self::BLOCK
        } else {
            Self::default()
        };
        let content = args.len().saturating_sub(1);
        let inner = args
            .iter()
            .enumerate()
            .fold(Self::default(), |all, (index, arg)| {
                let shown = Self::of(arg);
                // The walk makes blocks of the content, the last argument.
                all.with(if index == content {
                    shown
                } else {
                    shown.without(Self::ITEM)
                })
            });
        // These make their argument one text, so what is in it is no
        // picture, table or caption of the float around them.
        if inner.has(Self::ITEM.with(Self::CAPTION)) && is_structural(name) {
            let text = Self::ITEM
                .with(Self::CAPTION)
                .with(Self::STARRED)
                .with(Self::BOXED);
            return own.with(inner.without(text));
        }
        own.with(inner)
    }

    /// What an environment holds.
    pub(super) fn in_environment(name: &str, body: &[Node]) -> Self {
        // Another file, of which the walk shows nothing.
        if name.trim_end_matches('*') == "filecontents" {
            return Self::BLOCK;
        }
        let inner = Self::of(body);
        if TABULAR_ENVS.contains(&name.trim_end_matches('*')) {
            // A picture in a cell makes no block, so a caption that waits for
            // one would name nothing: it is the caption of the table.
            inner
                .without(Self::PICTURE)
                .with(Self::TABLE)
                .with(Self::BLOCK)
        } else if inner.has(Self::CAPTION)
            && float_env(name.trim_end_matches('*'))
                .is_some_and(|(_, scope)| scope == FloatScope::Box)
        {
            inner.with(Self::BLOCK).with(Self::BOXED)
        } else {
            inner.with(Self::BLOCK)
        }
    }

    /// What a list of nodes holds.
    pub(super) fn of(nodes: &[Node]) -> Self {
        nodes.iter().fold(Self::default(), |all, node| match node {
            Node::Group(inner) => all.with(Self::of(inner)),
            Node::Macro { shows, .. } | Node::Environment { shows, .. } => all.with(*shows),
            Node::Text(_) | Node::Cells(_) | Node::Math { .. } => all,
        })
    }

    /// True when `what` is somewhere in `nodes`.
    pub(super) fn any(nodes: &[Node], what: Self) -> bool {
        nodes.iter().any(|node| match node {
            Node::Group(inner) => Self::any(inner, what),
            Node::Macro { shows, .. } | Node::Environment { shows, .. } => shows.has(what),
            Node::Text(_) | Node::Cells(_) | Node::Math { .. } => false,
        })
    }
}

/// True for an argument with nothing in it.
fn is_blank(nodes: &[Node]) -> bool {
    nodes.iter().all(|node| match node {
        Node::Text(text) => text.trim().is_empty(),
        Node::Group(inner) => is_blank(inner),
        _ => false,
    })
}
