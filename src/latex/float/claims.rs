// SPDX-License-Identifier: Apache-2.0

//! Which captions of a float the picture or the table at hand claims.

use std::collections::VecDeque;

use super::{Caption, Lifted, Token};
use crate::latex::shows::Shows;
use crate::latex::vocab::FloatKind;

/// What a caption or a label names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    /// The pictures or the tables of the float.
    Kind(FloatKind),
    /// Whatever comes, because the body shows neither.
    Any,
    /// Nothing the float shows.
    Nothing,
}

/// A float being walked, with what no picture or table has claimed yet.
pub(in crate::latex) struct Float {
    pub(super) kind: FloatKind,
    /// True for a numbered part of the float around it.
    pub(super) part: bool,
    /// What the label names.
    target: Target,
    pub(super) label: Option<String>,
    figures: Queue,
    tables: Queue,
    /// The captions that name neither kind, in order.
    others: VecDeque<Caption>,
    /// Each caption the walk will step over: its claim, its order and what
    /// it names.
    ahead: VecDeque<(usize, Option<(usize, Target)>)>,
}

/// The captions of one kind, and how far the walk is in them.
#[derive(Default)]
struct Queue {
    captions: VecDeque<Caption>,
    pace: Pace,
}

/// Counts the groups of captions of a float.
///
/// A float can show several pictures, each with a caption, all of them above
/// their picture or all below. What stands first tells which, and a new
/// group begins where that order starts over. Where there are as many
/// captions as pictures, they go together in order, wherever they stand.
#[derive(Default)]
struct Pace {
    /// Each item is a group of its own.
    paired: bool,
    /// How many items came before, when they are paired.
    items: usize,
    group: usize,
    captions_first: Option<bool>,
    /// What came last: a caption, or else an item.
    after_caption: Option<bool>,
}

impl Pace {
    /// Pass a caption, and return its group.
    fn caption(&mut self) -> usize {
        if *self.captions_first.get_or_insert(true) && self.after_caption == Some(false) {
            self.group += 1;
        }
        self.after_caption = Some(true);
        self.group
    }

    /// Pass a picture or a table, and return its group.
    fn item(&mut self) -> usize {
        if self.paired {
            self.items += 1;
            return self.items - 1;
        }
        if !*self.captions_first.get_or_insert(false) && self.after_caption == Some(true) {
            self.group += 1;
        }
        self.after_caption = Some(false);
        self.group
    }
}

impl Queue {
    /// Number the captions by the groups `tokens` make. Captions behind the
    /// last item belong to it, whatever the order before was.
    fn new(kind: FloatKind, tokens: &[Token], mut captions: VecDeque<Caption>) -> Self {
        let items = tokens
            .iter()
            .filter(|token| matches!(token, Token::Item(shown) if *shown == kind))
            .count();
        if items == captions.len() {
            for (group, caption) in captions.iter_mut().enumerate() {
                caption.group = group;
            }
            return Self {
                captions,
                pace: Pace {
                    paired: true,
                    ..Pace::default()
                },
            };
        }
        let mut pace = Pace::default();
        let mut next = captions.iter_mut().peekable();
        for token in tokens {
            match token {
                Token::Caption(order) => {
                    if let Some(caption) = next.next_if(|caption| caption.order == *order) {
                        caption.group = pace.caption();
                    }
                }
                Token::Item(shown) if *shown == kind => {
                    pace.item();
                }
                Token::Item(_) => {}
            }
        }
        if pace.captions_first == Some(true) && pace.after_caption == Some(true) {
            for caption in captions.iter_mut().rev() {
                if caption.group < pace.group || pace.group == 0 {
                    break;
                }
                caption.group -= 1;
            }
        }
        Self {
            captions,
            pace: Pace {
                captions_first: pace.captions_first,
                ..Pace::default()
            },
        }
    }

    /// The captions of the next item.
    fn claim(&mut self) -> Vec<Caption> {
        let group = self.pace.item();
        let count = self
            .captions
            .iter()
            .take_while(|caption| caption.group <= group)
            .count();
        self.captions.drain(..count).collect()
    }
}

impl Float {
    /// A float of `kind` whose body holds what `shows` says.
    pub(super) fn new(kind: FloatKind, part: bool, shows: Shows, lifted: &mut Lifted) -> Self {
        let shown = |kind| match kind {
            FloatKind::Figure => shows.has(Shows::PICTURE),
            FloatKind::Table => shows.has(Shows::TABLE),
        };
        if shown(kind) && shown(kind.other()) {
            lifted.tell_kinds_apart();
        }
        // A float that shows only the other kind is that kind.
        let target = |kind: FloatKind| match (shown(kind), shown(kind.other())) {
            (true, _) => Target::Kind(kind),
            (false, true) => Target::Kind(kind.other()),
            (false, false) => Target::Any,
        };
        let captions_of = |kind| {
            let mut captions = lifted.captions.iter();
            captions.any(|caption| caption.kind == kind && caption.role.is_none())
        };
        let has_figure = captions_of(FloatKind::Figure);
        let has_table = captions_of(FloatKind::Table);
        let named = |kind: FloatKind| match target(kind) {
            // The other kind has a caption of its own.
            Target::Kind(shown) if shown != kind && has_figure && has_table => Target::Nothing,
            target => target,
        };
        let mut figures = VecDeque::new();
        let mut tables = VecDeque::new();
        let mut others = VecDeque::new();
        let mut targets = Vec::with_capacity(lifted.captions.len());
        for caption in std::mem::take(&mut lifted.captions) {
            let target = match caption.role {
                Some(_) => Target::Nothing,
                None => named(caption.kind),
            };
            targets.push(target);
            match target {
                Target::Kind(FloatKind::Figure) => figures.push_back(caption),
                Target::Kind(FloatKind::Table) => tables.push_back(caption),
                Target::Any | Target::Nothing => others.push_back(caption),
            }
        }
        let ahead = std::mem::take(&mut lifted.steps)
            .into_iter()
            .map(|(claim, order)| (claim, order.map(|order| (order, targets[order]))))
            .collect();
        Self {
            kind,
            part,
            target: target(kind),
            label: lifted.label.take(),
            figures: Queue::new(FloatKind::Figure, &lifted.tokens, figures),
            tables: Queue::new(FloatKind::Table, &lifted.tokens, tables),
            others,
            ahead,
        }
    }

    fn queue(&mut self, kind: FloatKind) -> &mut Queue {
        match kind {
            FloatKind::Figure => &mut self.figures,
            FloatKind::Table => &mut self.tables,
        }
    }

    /// The walk steps over the caption of `claim`, which the float has read.
    /// Returns it when it names nothing the float shows.
    pub(super) fn step_over_caption(&mut self, claim: usize) -> Option<Caption> {
        // Those before it stood where the walk does not come by.
        let at = self.ahead.iter().position(|(step, _)| *step == claim)?;
        let (order, target) = self.ahead.drain(..=at).next_back()?.1?;
        if let Target::Kind(kind) = target {
            self.queue(kind).pace.caption();
            return None;
        }
        let at = self
            .others
            .binary_search_by_key(&order, |caption| caption.order)
            .ok()?;
        let mut caption = self.others.remove(at)?;
        if target == Target::Any && caption.label.is_none() {
            caption.label = self.label.take();
        }
        Some(caption)
    }

    /// The captions the next item of `kind` takes.
    pub(super) fn claim(&mut self, kind: FloatKind) -> Vec<Caption> {
        if self.target == Target::Any {
            let others = std::mem::take(&mut self.others);
            let (left, claimed) = others
                .into_iter()
                .partition(|caption| caption.role.is_some());
            self.others = left;
            claimed.into()
        } else {
            self.queue(kind).claim()
        }
    }

    /// True when the label of the float names its items of `kind`.
    pub(super) fn is_label_of(&self, kind: FloatKind) -> bool {
        self.target == Target::Any || self.target == Target::Kind(kind)
    }

    /// The captions nothing took, in the order of the source, and the label.
    pub(super) fn finish(self) -> (Vec<Caption>, Option<String>) {
        let mut left = Vec::from(self.others);
        left.extend(self.figures.captions);
        left.extend(self.tables.captions);
        left.sort_by_key(|caption| caption.order);
        (left, self.label)
    }
}

impl Lifted {
    /// In a float with pictures and tables and as many captions as both
    /// together, none stating its type, each caption is of the kind
    /// of the item it goes with.
    fn tell_kinds_apart(&mut self) {
        let items = self.tokens.iter().filter_map(|token| match token {
            Token::Item(kind) => Some(*kind),
            Token::Caption(_) => None,
        });
        if self.captions.iter().any(|caption| caption.stated)
            || items.clone().count() != self.captions.len()
        {
            return;
        }
        for (caption, kind) in self.captions.iter_mut().zip(items) {
            caption.kind = kind;
        }
    }
}
