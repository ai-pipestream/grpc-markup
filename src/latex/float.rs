// SPDX-License-Identifier: Apache-2.0

//! Floats: the captions and labels of figures and tables, given to the
//! picture or the table they name.
//!
//! LaTeX lets a caption stand before or after what it describes, and a
//! figure hold parts with captions of their own. The wire has no float, so
//! the walk reads the captions of the body first and puts each one next to
//! its picture, or on its table, when that is emitted.

use crate::parse::{Block, Image, ParseError, Table};
use crate::proto::v1 as pb;
use crate::spans::Inline;

use super::flatten::{flatten_into, flatten_nodes};
use super::macros::{Flattened, Macros, address};
use super::parser::Node;
use super::shows::Shows;
use super::table::{TableParts, emit_tabular};
use super::vocab::{FloatKind, FloatScope, SUB_FLOATS, TABULAR_ENVS, box_spec, float_env};
use super::walk::{Ctx, Walk, label_key};

mod claims;
mod expand;

pub(super) use claims::Float;

/// The role of a caption that belongs to one part of a float. It stands
/// before its picture.
const PART: &str = "subfigure";

/// One flattened caption with the footnotes met in it.
struct Caption {
    text: String,
    spans: Vec<pb::InlineSpan>,
    notes: Vec<Flattened>,
    /// The kind it states, as `\captionof` does, or that of its float.
    kind: FloatKind,
    stated: bool,
    /// What it states when that is neither a figure nor a table, such as
    /// `listing`. Nothing the float shows takes it.
    role: Option<String>,
    /// The label inside it or right behind it.
    label: Option<String>,
    /// True without a number: often a note under the picture or its source.
    starred: bool,
    /// True without a number where every item has a numbered one, or all
    /// captions are at the first item.
    beside: bool,
    /// Its place among the captions of the float.
    order: usize,
    /// Which picture or table of its kind it goes with.
    item: usize,
}

/// What stands in a float, as far as it tells which caption is whose.
enum Token<'n> {
    /// A caption, by its order.
    Caption(usize),
    /// A caption that prints nothing, of the kind it states or its float has.
    Blank(FloatKind),
    /// Something with pictures or tables in it.
    Items(&'n Node),
}

/// What was lifted out of a float's body.
///
/// The nodes stay where they are: `claims` names them to the walk, which
/// steps over them, so that no level of nested floats copies the levels
/// under it.
struct Lifted<'n> {
    /// The kind of the float.
    kind: FloatKind,
    captions: Vec<Caption>,
    label: Option<String>,
    claims: Vec<usize>,
    tokens: Vec<Token<'n>>,
    /// Each caption the walk will step over: its claim, and its order, which
    /// one that prints nothing has not.
    steps: Vec<(usize, Option<usize>)>,
}

impl Walk<'_, '_> {
    /// Walk the body of a float environment. `shows` sums up what it holds.
    pub(super) fn float(
        &mut self,
        kind: FloatKind,
        scope: FloatScope,
        shows: Shows,
        body: &[Node],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        // What macros of the document make belongs to the float like what is
        // written in it.
        let written;
        let (body, shows) = if shows.has(Shows::CUSTOM) {
            written = expand::written_out(body, &self.macros);
            (written.as_slice(), Shows::of(&written))
        } else {
            (body, shows)
        };
        let captioned = shows.has(Shows::CAPTION);
        let around = self.floats.last().map(|float| float.kind);
        let (kind, reads) = match scope {
            FloatScope::Whole | FloatScope::Part => (kind, true),
            // A piece of a float is of its kind, and has its own label.
            FloatScope::Box => (
                around.unwrap_or(kind),
                captioned || (around.is_some() && shows.has_item()),
            ),
            FloatScope::Aligned => (around.unwrap_or(kind), captioned),
        };
        // What a float around this one looked through holds nothing that is
        // still to be found.
        if !reads || self.macros.is_claimed(body) {
            return self.nodes(body, ctx);
        }
        let mut lifted = Lifted::new(kind);
        lift(body, &self.macros, &mut lifted);
        let bare = lifted.claims.is_empty();
        if bare && matches!(scope, FloatScope::Box | FloatScope::Aligned) {
            return self.nodes(body, ctx);
        }
        self.walk_float(scope == FloatScope::Part, lifted, body, ctx)
    }

    /// Walk `\subfloat[caption]{content}` and its siblings.
    pub(super) fn sub_float(
        &mut self,
        name: &str,
        opt: Option<&str>,
        args: &[Vec<Node>],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let mut lifted = Lifted::new(if name == "subtable" {
            FloatKind::Table
        } else {
            FloatKind::Figure
        });
        if name == "subcaptionbox" {
            if args.len() > 1 {
                lifted.caption(&args[0], None, false, &self.macros);
            }
        } else if let Some(raw) = opt {
            lifted.caption(&self.macros.parse(raw), None, false, &self.macros);
        }
        let mut content = args.last().map(Vec::as_slice).unwrap_or_default();
        let written;
        if Shows::any(content, Shows::CUSTOM) {
            written = expand::written_out(content, &self.macros);
            content = &written;
        }
        lift(content, &self.macros, &mut lifted);
        self.walk_float(true, lifted, content, ctx)
    }

    fn walk_float(
        &mut self,
        part: bool,
        mut lifted: Lifted<'_>,
        body: &[Node],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let float = Float::new(lifted.kind, part, Shows::of(body), &mut lifted);
        self.floats.push(float);
        let result = self.nodes(body, ctx);
        let float = self.floats.pop().expect("pushed just above");
        self.macros.release(&lifted.claims);
        result?;
        let (captions, mut label) = float.finish();
        for caption in captions {
            // The label of the float is not that of a listing in it.
            let mut spare = caption.role.is_none().then(|| label.take()).flatten();
            self.emit_loose(caption, &mut spare)?;
            label = label.or(spare);
        }
        Ok(())
    }

    /// Emit a caption that nothing the float shows takes.
    fn emit_loose(
        &mut self,
        mut caption: Caption,
        spare: &mut Option<String>,
    ) -> Result<(), ParseError> {
        let role = caption.role.take();
        let role = role.as_deref().unwrap_or(caption.kind.name());
        self.emit_caption(caption, role, spare)
    }

    /// Emit a caption under its own label, or under `spare` when it has none.
    fn emit_caption(
        &mut self,
        caption: Caption,
        role: &str,
        spare: &mut Option<String>,
    ) -> Result<(), ParseError> {
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Caption,
            role: role.to_owned(),
            text: caption.text,
            spans: caption.spans,
            anchor_id: caption.label.or_else(|| spare.take()),
            ..Block::default()
        })?;
        self.emit_notes(caption.notes)
    }

    /// The walk steps over a caption that a float has read. One that nothing
    /// takes stands where the source has it.
    pub(super) fn step_over_caption(
        &mut self,
        args: &[Vec<Node>],
        buffer: &mut Inline,
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let float = self.floats.last_mut();
        let Some(caption) = float.and_then(|float| float.step_over_caption(address(args))) else {
            return Ok(());
        };
        self.flush(buffer, ctx)?;
        self.emit_loose(caption, &mut None)
    }

    /// The label and the captions the next item of `kind` claims from the
    /// open floats: those of its part, then those of the whole.
    fn claim(&mut self, kind: FloatKind) -> (Option<String>, Vec<Caption>, Vec<Caption>) {
        let mut part = Vec::new();
        let mut whole = Vec::new();
        let mut label = None;
        for float in self.floats.iter_mut().rev() {
            let mut captions = float.claim(kind);
            if kind == FloatKind::Figure && !float.part {
                // The picture takes the first one.
                captions.sort_by_key(|caption| caption.beside);
            }
            if label.is_none() {
                label = captions
                    .iter_mut()
                    .filter(|caption| caption.stated)
                    .find_map(|caption| caption.label.take());
            }
            if label.is_none() && float.is_label_of(kind) {
                label = float.label.take();
            }
            if label.is_none() {
                label = captions.iter_mut().find_map(|caption| caption.label.take());
            }
            if float.part {
                part.append(&mut captions);
            } else {
                whole.append(&mut captions);
            }
        }
        (label, part, whole)
    }

    /// Emit a picture with the captions it claims. The caption of its part
    /// goes before it, the caption of the whole float after it.
    pub(super) fn float_image(&mut self, mut image: Image) -> Result<(), ParseError> {
        let (label, part, whole) = self.claim(FloatKind::Figure);
        // A picture that has its own label leaves the float's to a caption,
        // or a reference to the whole float would find nothing.
        let mut spare = match image.anchor_id {
            Some(_) => label,
            None => {
                image.anchor_id = label;
                None
            }
        };
        if let Some(caption) = joined(part) {
            let mut spare = whole.is_empty().then(|| spare.take()).flatten();
            self.emit_caption(caption, PART, &mut spare)?;
        }
        self.emitter.image(image)?;
        if spare.is_none() && !whole.is_empty() {
            spare = self.label_of_whole(FloatKind::Figure);
        }
        for (index, caption) in whole.into_iter().enumerate() {
            let role = if index == 0 { "" } else { "figure" };
            self.emit_caption(caption, role, &mut spare)?;
        }
        Ok(())
    }

    /// Emit a `tabular` with the caption and label it claims, and the
    /// footnotes of that caption.
    pub(super) fn tabular(&mut self, body: &[Node]) -> Result<(), ParseError> {
        let parts = TableParts::of(body);
        // A `longtable` holds its caption and label in the body.
        let mut lifted = Lifted::new(FloatKind::Table);
        for part in [parts.head, parts.rows, parts.foot] {
            lift(part, &self.macros, &mut lifted);
        }
        // The caption over a head that is only printed on later pages says
        // "continued", unless there is no other.
        let mut later = Lifted::new(FloatKind::Table);
        lift(parts.columns_only, &self.macros, &mut later);
        if lifted.captions.is_empty() {
            lifted.captions = later.captions;
        }
        lifted.claims.append(&mut later.claims);

        let (label, part, mut whole) = self.claim(FloatKind::Table);
        let own = lifted.label.or(later.label).or_else(|| {
            let mut captions = lifted.captions.iter_mut();
            captions.find_map(|caption| caption.label.take())
        });
        let (anchor_id, mut spare) = match own {
            Some(_) => (own, label),
            None => (label, None),
        };
        if anchor_id.is_some() && !whole.is_empty() {
            spare = spare.or_else(|| self.label_of_whole(FloatKind::Table));
        }
        // A table has one label, so the caption of the whole float stands
        // alone when it has another.
        let mut apart = Vec::new();
        if spare.is_some() || whole.iter().any(|caption| caption.label.is_some()) {
            apart.append(&mut whole);
        }
        let captions = lifted.captions.into_iter().chain(part).chain(whole);
        let (caption, notes) = match joined(captions.collect()) {
            Some(caption) => (Some(caption.text), caption.notes),
            None => (None, Vec::new()),
        };
        let table = Table {
            caption,
            anchor_id,
            ..Table::default()
        };
        emit_tabular(self.emitter, &self.macros, table, &parts)?;
        self.macros.release(&lifted.claims);
        self.emit_notes(notes)?;
        for caption in apart {
            self.emit_caption(caption, FloatKind::Table.name(), &mut spare)?;
        }
        Ok(())
    }

    /// The label a float around the item at hand still has.
    fn label_of_whole(&mut self, kind: FloatKind) -> Option<String> {
        self.floats
            .iter_mut()
            .filter(|float| !float.part && float.is_label_of(kind))
            .find_map(|float| float.label.take())
    }
}

/// Several captions as one, in order.
fn joined(captions: Vec<Caption>) -> Option<Caption> {
    let mut captions = captions.into_iter();
    let mut first = captions.next()?;
    for caption in captions {
        first.text.push(' ');
        let shift = u32::try_from(first.text.chars().count()).unwrap_or(u32::MAX);
        first.text.push_str(&caption.text);
        first
            .spans
            .extend(caption.spans.into_iter().map(|mut span| {
                if let Some(range) = span.range.as_mut() {
                    range.start += shift;
                    range.end += shift;
                }
                span
            }));
        first.notes.extend(caption.notes);
        first.label = first.label.or(caption.label);
    }
    Some(first)
}

impl<'n> Lifted<'n> {
    fn new(kind: FloatKind) -> Self {
        Self {
            kind,
            captions: Vec::new(),
            label: None,
            claims: Vec::new(),
            tokens: Vec::new(),
            steps: Vec::new(),
        }
    }

    /// Take the nodes in `list` out of the walk.
    fn claim<T>(&mut self, list: &[T], macros: &Macros) {
        self.claims.push(macros.claim(list));
    }

    /// Read one caption, and return its order when it prints something.
    /// `stated` is the type a `\captionof` names.
    fn caption(
        &mut self,
        nodes: &[Node],
        stated: Option<&str>,
        starred: bool,
        macros: &Macros,
    ) -> Option<usize> {
        // Notes of earlier text stay in front of the ones met here.
        let earlier = macros.notes.take();
        let mut inline = Inline::default();
        flatten_into(nodes, macros, 0, &mut inline);
        let notes = macros.notes.replace(earlier);
        let (text, spans) = inline.take();
        let label = label_in(nodes, macros);
        let stated = stated.filter(|name| !name.is_empty());
        let (kind, role) = match stated.map(|name| (name, stated_kind(name))) {
            Some((_, Some(kind))) => (kind, None),
            Some((name, None)) => (self.kind, Some(name.to_owned())),
            None => (self.kind, None),
        };
        if text.is_empty() {
            self.label = self.label.take().or(label);
            if role.is_none() {
                self.tokens.push(Token::Blank(kind));
            }
            return None;
        }
        let order = self.captions.len();
        self.tokens.push(Token::Caption(order));
        self.captions.push(Caption {
            text,
            spans,
            notes,
            kind,
            stated: stated.is_some(),
            role,
            label,
            starred,
            beside: false,
            order,
            item: 0,
        });
        Some(order)
    }

    /// Keep `key` for the caption right before it, else for the float.
    /// False when both have a label.
    fn keep_label(&mut self, key: String) -> bool {
        let slot = match (self.tokens.last(), self.captions.last_mut()) {
            (Some(Token::Caption(_)), Some(caption)) if caption.label.is_none() => {
                &mut caption.label
            }
            _ => &mut self.label,
        };
        let free = slot.is_none();
        slot.get_or_insert(key);
        free
    }
}

/// Lift the captions and the label of a float out of `nodes`, its body. A
/// part or a piece with a picture or a table of its own is left whole.
fn lift<'n>(nodes: &'n [Node], macros: &Macros, lifted: &mut Lifted<'n>) {
    for node in nodes {
        match node {
            Node::Macro {
                name, args, shows, ..
            } if matches!(name.as_str(), "caption" | "captionof")
                && !macros.overrides(name)
                && !args.is_empty()
                && !macros.is_claimed(args) =>
            {
                let stated = stated_type(name, args, macros);
                lifted.claim(args, macros);
                if let Some(text) = args.last() {
                    let order =
                        lifted.caption(text, stated.as_deref(), shows.has(Shows::STARRED), macros);
                    lifted.steps.push((address(args), order));
                }
            }
            Node::Macro { name, args, .. } if name == "label" && !macros.is_claimed(args) => {
                if let Some(key) = label_key(args, macros)
                    && lifted.keep_label(key)
                {
                    lifted.claim(args, macros);
                }
            }
            Node::Macro { name, args, .. }
                if box_spec(name).is_some() && !macros.overrides(name) =>
            {
                for arg in args {
                    lift(arg, macros, lifted);
                }
            }
            Node::Group(inner) => lift(inner, macros, lifted),
            Node::Environment {
                name, body, shows, ..
            } if is_transparent(name, *shows) => {
                if shows.has(Shows::CAPTION) {
                    lifted.claim(body, macros);
                }
                lift(body, macros, lifted);
            }
            Node::Macro { shows, .. } | Node::Environment { shows, .. } => {
                if shows.has_item() {
                    lifted.tokens.push(Token::Items(node));
                }
            }
            Node::Text(_) | Node::Cells(_) | Node::Math { .. } => {}
        }
    }
}

/// True when [`lift`] finds a caption in `nodes`, the body of a box: one in
/// a box inside it that has a picture is not its own.
fn has_own_caption(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Macro { shows, .. } | Node::Environment { shows, .. }
            if !shows.has(Shows::CAPTION) =>
        {
            false
        }
        Node::Macro { name, args, .. } => {
            matches!(name.as_str(), "caption" | "captionof")
                || (box_spec(name).is_some() && args.iter().any(|arg| has_own_caption(arg)))
        }
        Node::Environment {
            name, body, shows, ..
        } => is_transparent(name, *shows) && has_own_caption(body),
        Node::Group(inner) => has_own_caption(inner),
        Node::Text(_) | Node::Cells(_) | Node::Math { .. } => false,
    })
}

/// The type a `\captionof` names.
pub(super) fn stated_type(name: &str, args: &[Vec<Node>], macros: &Macros) -> Option<String> {
    (name == "captionof" && args.len() > 1).then(|| flatten_nodes(&args[0], macros))
}

/// The kind of figure or table a stated type is, such as `subfigure`.
pub(super) fn stated_kind(stated: &str) -> Option<FloatKind> {
    match float_env(stated.trim_end_matches('*'))? {
        (kind, FloatScope::Whole | FloatScope::Part) => Some(kind),
        (_, FloatScope::Box | FloatScope::Aligned) => None,
    }
}

/// True when what is in an environment inside a float belongs to that float
/// and not to the environment itself.
fn is_transparent(name: &str, shows: Shows) -> bool {
    let base = name.trim_end_matches('*');
    if TABULAR_ENVS.contains(&base) || base == "filecontents" {
        return false;
    }
    match float_env(base) {
        Some((_, FloatScope::Whole | FloatScope::Part)) => false,
        Some((_, FloatScope::Box)) => !shows.has_item(),
        Some((_, FloatScope::Aligned)) | None => true,
    }
}

/// The first `\label` inside an argument.
pub(super) fn label_in(nodes: &[Node], macros: &Macros) -> Option<String> {
    nodes.iter().find_map(|node| match node {
        Node::Macro { name, args, .. } if name == "label" => label_key(args, macros),
        Node::Macro { args, .. } => args.iter().find_map(|arg| label_in(arg, macros)),
        Node::Group(inner) => label_in(inner, macros),
        _ => None,
    })
}

/// True for the macros [`Walk::sub_float`] walks.
pub(super) fn is_sub_float(name: &str) -> bool {
    SUB_FLOATS.contains(&name)
}
