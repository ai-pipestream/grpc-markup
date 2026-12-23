// SPDX-License-Identifier: Apache-2.0

//! Which captions of a float the picture or the table at hand claims.

use std::collections::VecDeque;

use super::{Caption, Lifted, Token, has_own_caption};
use crate::latex::parser::Node;
use crate::latex::shows::Shows;
use crate::latex::vocab::{FloatKind, FloatScope, TABULAR_ENVS, float_env, is_picture};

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

/// The captions of one kind, by the item they go with.
struct Queue {
    captions: VecDeque<Caption>,
    /// How many items of the kind came by.
    items: usize,
}

impl Queue {
    fn new(mut captions: Vec<Caption>) -> Self {
        captions.sort_by_key(|caption| caption.item);
        Self {
            captions: captions.into(),
            items: 0,
        }
    }

    /// The captions of the next item.
    fn claim(&mut self) -> Vec<Caption> {
        let item = self.items;
        self.items += 1;
        let captions = self.captions.iter();
        let count = captions.take_while(|caption| caption.item <= item).count();
        self.captions.drain(..count).collect()
    }
}

/// The item of a caption that goes with none.
const LOOSE: usize = usize::MAX;

/// One thing in the line of captions, pictures and tables of a float.
#[derive(Clone, Copy)]
enum Slot {
    Item {
        kind: FloatKind,
        /// Its place among all of its kind.
        place: usize,
        /// True in a box with a caption of its own.
        captioned: bool,
    },
    Caption {
        kind: FloatKind,
        /// Its place in [`Lifted::captions`]; none for one without text.
        order: Option<usize>,
        starred: bool,
    },
}

/// The item each caption of `line` goes with, in order; `None` for one that
/// goes with none. No list at all when the captions stand together and are
/// not one for each item: they are those of the whole float.
///
/// As many captions as items go with them in order, wherever they stand.
/// Those without a number do not count for that beside others, since they
/// are often notes. Otherwise a caption goes with the item it stands at,
/// below it or above it as the first one does.
fn items_of_captions(line: &[Slot]) -> Option<Vec<Option<usize>>> {
    let mut items = 0_usize;
    let mut stands = Vec::new();
    for slot in line {
        match slot {
            Slot::Item { .. } => items += 1,
            Slot::Caption { starred, .. } => stands.push((items, *starred)),
        }
    }
    let last = items.checked_sub(1)?;
    let numbered = stands.iter().filter(|(_, starred)| !starred).count();
    if numbered == items || (numbered == 0 && stands.len() == items) {
        let mut next = 0..items;
        let pair = |&(before, starred): &(usize, bool)| {
            if starred && numbered > 0 {
                Some(before.saturating_sub(1))
            } else {
                next.next()
            }
        };
        return Some(stands.iter().map(pair).collect());
    }
    let first = stands.first()?.0;
    if stands.iter().all(|(before, _)| *before == first) {
        return None;
    }
    let above = first == 0;
    let near = |&(before, starred): &(usize, bool)| match (above, before == items) {
        // Below the last item, where the others stand above theirs.
        (true, true) if starred && items > 1 => None,
        (true, _) => Some(before.min(last)),
        (false, _) => Some(before.saturating_sub(1)),
    };
    Some(stands.iter().map(near).collect())
}

impl Float {
    /// A float of `kind` whose body holds what `shows` says.
    pub(super) fn new(kind: FloatKind, part: bool, shows: Shows, lifted: &mut Lifted<'_>) -> Self {
        let shown = |kind| match kind {
            FloatKind::Figure => shows.has(Shows::PICTURE),
            FloatKind::Table => shows.has(Shows::TABLE),
        };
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
        lifted.match_up(shown(kind) && shown(kind.other()), named);
        let mut figures = Vec::new();
        let mut tables = Vec::new();
        let mut others = VecDeque::new();
        let mut targets = Vec::with_capacity(lifted.captions.len());
        for caption in std::mem::take(&mut lifted.captions) {
            let target = match caption.role {
                None if caption.item != LOOSE => named(caption.kind),
                _ => Target::Nothing,
            };
            targets.push(target);
            match target {
                Target::Kind(FloatKind::Figure) => figures.push(caption),
                Target::Kind(FloatKind::Table) => tables.push(caption),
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
            figures: Queue::new(figures),
            tables: Queue::new(tables),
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
        if matches!(target, Target::Kind(_)) {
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

impl Lifted<'_> {
    /// The captions in line with the pictures and tables they stand among.
    fn line(&self) -> Vec<Slot> {
        let mut line = Vec::with_capacity(self.tokens.len());
        let mut counts = (0, 0);
        for token in &self.tokens {
            match token {
                Token::Caption(order) => {
                    let caption = &self.captions[*order];
                    if caption.role.is_none() {
                        line.push(Slot::Caption {
                            kind: caption.kind,
                            order: Some(*order),
                            starred: caption.starred,
                        });
                    }
                }
                Token::Blank(kind) => line.push(Slot::Caption {
                    kind: *kind,
                    order: None,
                    starred: false,
                }),
                Token::Items(node) => {
                    items_in(std::slice::from_ref(*node), false, &mut counts, &mut line);
                }
            }
        }
        // A picture that has its caption leaves these to the others.
        let bare = |slot: &Slot| {
            matches!(
                slot,
                Slot::Item {
                    captioned: false,
                    ..
                }
            )
        };
        if line.iter().any(bare) {
            line.retain(|slot| bare(slot) || matches!(slot, Slot::Caption { .. }));
        }
        line
    }

    /// Give each caption its item, or [`LOOSE`] for none. `both` is
    /// true in a float that shows pictures and tables, where captions that
    /// do not state their type are of that of their item.
    fn match_up(&mut self, both: bool, named: impl Fn(FloatKind) -> Target) {
        // One caption and one thing to show, as most floats have. In a box
        // may be another with a caption of its own.
        let in_boxes = |token: &Token<'_>| match token {
            Token::Items(Node::Environment { name, shows, .. }) => {
                let scope = float_env(name.trim_end_matches('*')).map(|(_, scope)| scope);
                scope == Some(FloatScope::Box) && shows.has(Shows::CAPTION)
            }
            Token::Items(_) | Token::Caption(_) | Token::Blank(_) => false,
        };
        if self.captions.is_empty()
            || (self.captions.len() == 1
                && self.tokens.len() < 3
                && !self.tokens.iter().any(in_boxes))
        {
            return;
        }
        let line = self.line();
        if both
            && !self.captions.iter().any(|caption| caption.stated)
            && let Some(items) = items_of_captions(&line)
        {
            self.place(&line, &items, true);
            return;
        }
        for kind in [FloatKind::Figure, FloatKind::Table] {
            let mut own = line.clone();
            own.retain(|slot| match slot {
                Slot::Item { kind: shown, .. } => *shown == kind,
                Slot::Caption { kind: stated, .. } => named(*stated) == Target::Kind(kind),
            });
            // Those of the whole float are at its first item.
            let items = items_of_captions(&own).unwrap_or_else(|| vec![Some(0); own.len()]);
            self.place(&own, &items, false);
        }
    }

    /// Write the items down that [`items_of_captions`] found for `line`, and
    /// their kinds where they tell those of the captions.
    fn place(&mut self, line: &[Slot], items: &[Option<usize>], tells_kind: bool) {
        let mut places = Vec::new();
        for slot in line {
            if let Slot::Item { kind, place, .. } = slot {
                places.push((*kind, *place));
            }
        }
        let numbered = |slot: &&Slot| matches!(slot, Slot::Caption { starred: false, .. });
        let count = line.iter().filter(numbered).count();
        let whole = items.iter().all(|item| *item == Some(0));
        let paired = whole || count == places.len();
        let captions = line.iter().filter_map(|slot| match slot {
            Slot::Caption { order, .. } => Some(*order),
            Slot::Item { .. } => None,
        });
        for (order, item) in captions.zip(items) {
            match (order, item) {
                (Some(order), Some(item)) => {
                    if let Some(place) = places.get(*item) {
                        let caption = &mut self.captions[order];
                        if tells_kind {
                            caption.kind = place.0;
                        }
                        caption.item = place.1;
                        caption.beside = paired && caption.starred;
                    }
                }
                (Some(order), None) => self.captions[order].item = LOOSE,
                (None, _) => {}
            }
        }
    }
}

/// The pictures and tables the walk will come by in `nodes`, in order.
/// `captioned` is true in a box that has a caption, and `counts` says how
/// many pictures and tables came before.
fn items_in(nodes: &[Node], captioned: bool, counts: &mut (usize, usize), line: &mut Vec<Slot>) {
    for node in nodes {
        let (kind, count) = match node {
            Node::Group(inner) => {
                items_in(inner, captioned, counts, line);
                continue;
            }
            Node::Macro { shows, .. } | Node::Environment { shows, .. } if !shows.has_item() => {
                continue;
            }
            Node::Macro { name, .. } if is_picture(name) => (FloatKind::Figure, &mut counts.0),
            Node::Macro { args, .. } => {
                // Only the content, the last one, makes blocks.
                if let Some(content) = args.last() {
                    items_in(content, captioned, counts, line);
                }
                continue;
            }
            Node::Environment {
                name, body, shows, ..
            } => {
                let base = name.trim_end_matches('*');
                if TABULAR_ENVS.contains(&base) {
                    (FloatKind::Table, &mut counts.1)
                } else {
                    let scope = float_env(base).map(|(_, scope)| scope);
                    let boxed = matches!(scope, Some(FloatScope::Whole | FloatScope::Box));
                    let captioned =
                        captioned || (boxed && shows.has(Shows::CAPTION) && has_own_caption(body));
                    items_in(body, captioned, counts, line);
                    continue;
                }
            }
            Node::Text(_) | Node::Cells(_) | Node::Math { .. } => continue,
        };
        line.push(Slot::Item {
            kind,
            place: *count,
            captioned,
        });
        *count += 1;
    }
}
