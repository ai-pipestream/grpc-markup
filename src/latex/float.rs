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
use super::macros::{Flattened, Macros};
use super::parser::Node;
use super::shows::Shows;
use super::table::{TableParts, emit_tabular};
use super::vocab::{FloatKind, SUB_FLOATS, TABULAR_ENVS, box_spec, float_env};
use super::walk::{Ctx, Walk, label_key};

/// The role of a caption that belongs to one part of a float. It stands
/// before its picture.
const PART: &str = "subfigure";

/// A float being walked, with what no picture or table has claimed yet.
pub(super) struct Float {
    /// What the label names; `None` when the body shows neither.
    target: Option<FloatKind>,
    captions: Vec<Caption>,
    label: Option<String>,
}

/// One flattened caption with the footnotes met in it.
struct Caption {
    text: String,
    spans: Vec<pb::InlineSpan>,
    notes: Vec<Flattened>,
    /// The kind a `\captionof` states.
    stated: Option<FloatKind>,
    /// A label that is this caption's and not the whole float's.
    label: Option<String>,
    /// What it names, as [`Float::target`].
    target: Option<FloatKind>,
    /// Its role when nothing claims it.
    role: &'static str,
}

/// What was lifted out of a float's body.
///
/// The nodes stay where they are: `claims` names them to the walk, which
/// steps over them, so that no level of nested floats copies the levels
/// under it.
#[derive(Default)]
struct Lifted {
    captions: Vec<Caption>,
    label: Option<String>,
    claims: Vec<usize>,
}

impl Walk<'_, '_> {
    /// Walk the body of a float environment. `shows` sums up what it holds.
    pub(super) fn float(
        &mut self,
        kind: FloatKind,
        always: bool,
        shows: Shows,
        body: &[Node],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let mut lifted = Lifted::default();
        // What a float around this one looked through holds no caption that
        // is still to be found.
        if shows.has(Shows::CAPTION) && !self.macros.is_claimed(body) {
            lift(body, &self.macros, &mut lifted);
        } else if always {
            // Only the label can be its own; no need to look any deeper.
            if let Some((key, args)) = body.iter().find_map(|node| own_label(node, &self.macros)) {
                lifted.claim(args, &self.macros);
                lifted.label = Some(key);
            }
        }
        if !always && lifted.captions.is_empty() && lifted.label.is_none() {
            return self.nodes(body, ctx);
        }
        self.walk_float(kind, lifted, body, ctx)
    }

    /// Walk `\subfloat[caption]{content}` and its siblings.
    pub(super) fn sub_float(
        &mut self,
        name: &str,
        opt: Option<&str>,
        args: &[Vec<Node>],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let caption = if name == "subcaptionbox" {
            (args.len() > 1).then(|| read_caption(&args[0], None, &self.macros))
        } else {
            opt.map(|raw| read_caption(&self.macros.parse(raw), None, &self.macros))
        };
        let mut lifted = Lifted::default();
        lifted.captions.extend(caption.flatten());
        let content = args.last().map(Vec::as_slice).unwrap_or_default();
        lift(content, &self.macros, &mut lifted);
        let kind = if name == "subtable" {
            FloatKind::Table
        } else {
            FloatKind::Figure
        };
        self.walk_float(kind, lifted, content, ctx)
    }

    fn walk_float(
        &mut self,
        kind: FloatKind,
        mut lifted: Lifted,
        body: &[Node],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let picture = Shows::any(body, Shows::PICTURE);
        let table = Shows::any(body, Shows::TABLE);
        // A float that shows only the other kind is that kind.
        let target = |kind: FloatKind| match (kind, picture, table) {
            (FloatKind::Figure, true, _) | (FloatKind::Table, true, false) => {
                Some(FloatKind::Figure)
            }
            (FloatKind::Table, _, true) | (FloatKind::Figure, false, true) => {
                Some(FloatKind::Table)
            }
            (_, false, false) => None,
        };
        for caption in &mut lifted.captions {
            let kind = caption.stated.unwrap_or(kind);
            caption.target = target(kind);
            caption.role = match kind {
                FloatKind::Figure => "figure",
                FloatKind::Table => "table",
            };
        }
        let label = lifted.label.or_else(|| {
            lifted
                .captions
                .iter_mut()
                .filter(|caption| caption.stated.is_none())
                .find_map(|caption| caption.label.take())
        });
        self.floats.push(Float {
            target: target(kind),
            captions: lifted.captions,
            label,
        });
        let result = self.nodes(body, ctx);
        let float = self.floats.pop().expect("pushed just above");
        self.macros.release(&lifted.claims);
        result?;
        let mut label = float.label;
        for caption in float.captions {
            let role = caption.role;
            // A caption with a label of its own leaves the float's.
            let anchor = if caption.label.is_none() {
                label.take()
            } else {
                None
            };
            self.emit_caption(caption, role, anchor)?;
        }
        Ok(())
    }

    fn emit_caption(
        &mut self,
        caption: Caption,
        role: &str,
        anchor: Option<String>,
    ) -> Result<(), ParseError> {
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Caption,
            role: role.to_owned(),
            text: caption.text,
            spans: caption.spans,
            anchor_id: anchor.or(caption.label),
            ..Block::default()
        })?;
        self.emit_notes(caption.notes)
    }

    /// The label and the captions the next item of `kind` claims from the
    /// open floats: those of its part, then those of the whole.
    fn claim(&mut self, kind: FloatKind) -> (Option<String>, Vec<Caption>, Vec<Caption>) {
        let mut part = Vec::new();
        let mut whole = Vec::new();
        let mut label = None;
        for (depth, float) in self.floats.iter_mut().enumerate().rev() {
            let names = |target: Option<FloatKind>| target.is_none_or(|target| target == kind);
            let (mut captions, others): (Vec<_>, Vec<_>) = std::mem::take(&mut float.captions)
                .into_iter()
                .partition(|caption| names(caption.target));
            float.captions = others;
            if label.is_none() {
                label = captions
                    .iter_mut()
                    .filter(|caption| caption.stated.is_some())
                    .find_map(|caption| caption.label.take());
            }
            if label.is_none() && names(float.target) {
                label = float.label.take();
            }
            if depth > 0 {
                part.extend(captions);
            } else {
                whole = captions;
            }
        }
        (label, part, whole)
    }

    /// Emit a picture with the captions it claims. The caption of its part
    /// goes before it, the caption of the whole float after it.
    pub(super) fn float_image(&mut self, mut image: Image) -> Result<(), ParseError> {
        let (label, part, whole) = self.claim(FloatKind::Figure);
        image.anchor_id = label.or(image.anchor_id);
        if let Some(caption) = joined(part) {
            self.emit_caption(caption, PART, None)?;
        }
        self.emitter.image(image)?;
        // A picture that had its own label leaves the float's to the
        // caption, or a reference to the whole float would find nothing.
        let mut rest = self
            .floats
            .first_mut()
            .filter(|_| !whole.is_empty())
            .and_then(|float| float.label.take());
        for (index, caption) in whole.into_iter().enumerate() {
            let role = if index == 0 { "" } else { "figure" };
            self.emit_caption(caption, role, rest.take())?;
        }
        Ok(())
    }

    /// Emit a `tabular` with the caption and label it claims, and the
    /// footnotes of that caption.
    pub(super) fn tabular(&mut self, body: &[Node]) -> Result<(), ParseError> {
        let parts = TableParts::of(body);
        // A `longtable` holds its caption and label in the body.
        let mut lifted = Lifted::default();
        for part in [parts.head, parts.rows, parts.foot] {
            lift(part, &self.macros, &mut lifted);
        }
        // The caption over a head that is only printed on later pages says
        // "continued", unless there is no other.
        let mut later = Lifted::default();
        lift(parts.columns_only, &self.macros, &mut later);
        if lifted.captions.is_empty() {
            lifted.captions = later.captions;
        }
        lifted.label = lifted.label.or(later.label);
        lifted.claims.append(&mut later.claims);

        let (label, part, whole) = self.claim(FloatKind::Table);
        let own = lifted.captions.into_iter();
        let caption = joined(own.chain(part).chain(whole).collect());
        let (caption, inner, notes) = match caption {
            Some(caption) => (Some(caption.text), caption.label, caption.notes),
            None => (None, None, Vec::new()),
        };
        let table = Table {
            caption,
            anchor_id: lifted.label.or(label).or(inner),
            ..Table::default()
        };
        emit_tabular(self.emitter, &self.macros, table, &parts)?;
        self.macros.release(&lifted.claims);
        self.emit_notes(notes)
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

/// Read one caption; `None` when it prints nothing.
fn read_caption(nodes: &[Node], stated: Option<FloatKind>, macros: &Macros) -> Option<Caption> {
    // Notes of earlier text stay in front of the ones met here.
    let earlier = macros.notes.take();
    let mut inline = Inline::default();
    flatten_into(nodes, macros, 0, &mut inline);
    let notes = macros.notes.replace(earlier);
    let (text, spans) = inline.take();
    (!text.is_empty()).then(|| Caption {
        text,
        spans,
        notes,
        stated,
        label: label_in(nodes, macros),
        target: None,
        role: "",
    })
}

impl Lifted {
    /// Take the nodes in `list` out of the walk.
    fn claim<T>(&mut self, list: &[T], macros: &Macros) {
        self.claims.push(macros.claim(list));
    }
}

/// Lift the captions and the label of a float out of `nodes`, its body. A
/// part with a caption of its own is left whole.
fn lift(nodes: &[Node], macros: &Macros, lifted: &mut Lifted) {
    for node in nodes {
        match node {
            Node::Macro { name, args, .. }
                if matches!(name.as_str(), "caption" | "captionof")
                    && !macros.overrides(name)
                    && !args.is_empty()
                    && !macros.is_claimed(args) =>
            {
                let stated = if name == "captionof" && args.len() > 1 {
                    match flatten_nodes(&args[0], macros).as_str() {
                        "table" => Some(FloatKind::Table),
                        "figure" => Some(FloatKind::Figure),
                        _ => None,
                    }
                } else {
                    None
                };
                lifted.claim(args, macros);
                if let Some(text) = args.last() {
                    lifted.captions.extend(read_caption(text, stated, macros));
                }
            }
            Node::Macro { name, args, .. } if name == "label" && !macros.is_claimed(args) => {
                let Some(key) = label_key(args, macros) else {
                    continue;
                };
                // Behind a `\captionof` it names what that caption names.
                let slot = match lifted.captions.last_mut() {
                    Some(caption) if caption.stated.is_some() && caption.label.is_none() => {
                        &mut caption.label
                    }
                    _ => &mut lifted.label,
                };
                if slot.is_none() {
                    *slot = Some(key);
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
            _ => {}
        }
    }
}

/// True when the captions in an environment inside a float belong to that
/// float and not to the environment itself.
fn is_transparent(name: &str, shows: Shows) -> bool {
    let base = name.trim_end_matches('*');
    if TABULAR_ENVS.contains(&base) {
        return false;
    }
    match float_env(base) {
        Some((_, always)) => {
            !shows.has(Shows::CAPTION)
                || !(always || shows.has(Shows::PICTURE) || shows.has(Shows::TABLE))
        }
        None => true,
    }
}

/// The key of a `\label` node, and its arguments.
fn own_label<'n>(node: &'n Node, macros: &Macros) -> Option<(String, &'n [Vec<Node>])> {
    match node {
        Node::Macro { name, args, .. } if name == "label" && !macros.is_claimed(args) => {
            label_key(args, macros).map(|key| (key, args.as_slice()))
        }
        _ => None,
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
