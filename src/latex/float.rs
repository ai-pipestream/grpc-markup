// SPDX-License-Identifier: Apache-2.0

//! Floats: the captions and labels of figures and tables, given to the
//! picture or the table they name.
//!
//! LaTeX lets a caption stand before or after what it describes, and a
//! figure hold parts with captions of their own. The wire has no float, so
//! the walk lifts the captions out of the body first and puts each one next
//! to its picture, or on its table, when that is emitted.

use crate::parse::{Block, Image, ParseError, Table};
use crate::proto::v1 as pb;
use crate::spans::Inline;

use super::flatten::{flatten_into, flatten_nodes};
use super::macros::{Flattened, Macros};
use super::parser::Node;
use super::vocab::{FloatKind, SUB_FLOATS, TABULAR_ENVS, box_spec, float_env, is_picture};
use super::walk::{Ctx, Walk, label_key};

/// The role of a caption that belongs to one part of a float. It stands
/// before its picture.
const PART: &str = "subfigure";

/// A float being walked, with what no picture or table has claimed yet.
pub(super) struct Float {
    /// What the captions name; `None` when the body shows neither.
    target: Option<FloatKind>,
    /// The role of a caption nothing claims.
    role: &'static str,
    captions: Vec<Caption>,
    label: Option<String>,
}

/// One flattened caption with the footnotes met in it.
struct Caption {
    text: String,
    spans: Vec<pb::InlineSpan>,
    notes: Vec<Flattened>,
}

/// What was lifted out of a float's body.
#[derive(Default)]
struct Lifted {
    captions: Vec<Vec<Node>>,
    /// The kind a `\captionof` states.
    kind: Option<FloatKind>,
    label: Option<String>,
}

impl Walk<'_, '_> {
    /// Walk the body of a float environment.
    pub(super) fn float(
        &mut self,
        kind: FloatKind,
        always: bool,
        body: &[Node],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let mut lifted = Lifted::default();
        let kept = if has_caption(body) {
            lift(body, &self.macros, &mut lifted)
        } else if always {
            // Only the label can be its own; no need to look any deeper.
            let mut kept = body.to_vec();
            if let Some(at) = kept
                .iter()
                .position(|node| own_label(node, &self.macros).is_some())
            {
                lifted.label = own_label(&kept.remove(at), &self.macros);
            }
            kept
        } else {
            return self.nodes(body, ctx);
        };
        self.walk_float(kind, lifted, &kept, ctx)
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
            (args.len() > 1).then(|| args[0].clone())
        } else {
            opt.map(|raw| self.macros.parse(raw))
        };
        let mut lifted = Lifted::default();
        lifted.captions.extend(caption);
        let content = args.last().map(Vec::as_slice).unwrap_or_default();
        let kept = lift(content, &self.macros, &mut lifted);
        let kind = if name == "subtable" {
            FloatKind::Table
        } else {
            FloatKind::Figure
        };
        self.walk_float(kind, lifted, &kept, ctx)
    }

    fn walk_float(
        &mut self,
        kind: FloatKind,
        lifted: Lifted,
        body: &[Node],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let kind = lifted.kind.unwrap_or(kind);
        let other = match kind {
            FloatKind::Figure => FloatKind::Table,
            FloatKind::Table => FloatKind::Figure,
        };
        let label = lifted.label.or_else(|| {
            lifted
                .captions
                .iter()
                .find_map(|caption| label_in(caption, &self.macros))
        });
        let captions = lifted
            .captions
            .iter()
            .filter_map(|caption| self.read_caption(caption))
            .collect();
        self.floats.push(Float {
            target: [kind, other].into_iter().find(|kind| holds(body, *kind)),
            role: match kind {
                FloatKind::Figure => "figure",
                FloatKind::Table => "table",
            },
            captions,
            label,
        });
        let result = self.nodes(body, ctx);
        let float = self.floats.pop().expect("pushed just above");
        result?;
        let mut label = float.label;
        for caption in float.captions {
            self.emit_caption(caption, float.role, label.take())?;
        }
        Ok(())
    }

    fn read_caption(&mut self, nodes: &[Node]) -> Option<Caption> {
        // Notes of earlier text stay in front of the ones met here.
        let earlier = self.macros.notes.take();
        let mut inline = Inline::default();
        flatten_into(nodes, &self.macros, 0, &mut inline);
        let notes = self.macros.notes.replace(earlier);
        let (text, spans) = inline.take();
        (!text.is_empty()).then_some(Caption { text, spans, notes })
    }

    fn emit_caption(
        &mut self,
        caption: Caption,
        role: &str,
        anchor_id: Option<String>,
    ) -> Result<(), ParseError> {
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Caption,
            role: role.to_owned(),
            text: caption.text,
            spans: caption.spans,
            anchor_id,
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
            if float.target.is_some_and(|target| target != kind) {
                continue;
            }
            if label.is_none() {
                label = float.label.take();
            }
            let captions = std::mem::take(&mut float.captions);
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

    /// The table a `tabular` opens, with the caption and label it claims,
    /// and the footnotes of that caption.
    pub(super) fn float_table(&mut self, body: &[Node]) -> (Vec<Node>, Table, Vec<Flattened>) {
        // A `longtable` holds its caption and label in the body.
        let mut lifted = Lifted::default();
        let kept = lift(body, &self.macros, &mut lifted);
        let own: Vec<Caption> = lifted
            .captions
            .iter()
            .filter_map(|caption| self.read_caption(caption))
            .collect();
        let (label, part, whole) = self.claim(FloatKind::Table);
        let caption = joined(own.into_iter().chain(part).chain(whole).collect());
        let (caption, notes) = match caption {
            Some(caption) => (Some(caption.text), caption.notes),
            None => (None, Vec::new()),
        };
        let table = Table {
            caption,
            anchor_id: lifted.label.or(label),
            ..Table::default()
        };
        (kept, table, notes)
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
    }
    Some(first)
}

/// `nodes` without the captions and the label of the float they are the
/// body of. A part with a caption of its own is left whole.
fn lift(nodes: &[Node], macros: &Macros, lifted: &mut Lifted) -> Vec<Node> {
    let mut kept = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            Node::Macro { name, args, .. }
                if matches!(name.as_str(), "caption" | "captionof")
                    && !macros.overrides(name)
                    && !args.is_empty() =>
            {
                if name == "captionof" && args.len() > 1 {
                    lifted.kind = match flatten_nodes(&args[0], macros).as_str() {
                        "table" => Some(FloatKind::Table),
                        "figure" => Some(FloatKind::Figure),
                        _ => lifted.kind,
                    };
                }
                lifted.captions.extend(args.last().cloned());
            }
            Node::Macro { name, args, .. }
                if name == "label"
                    && lifted.label.is_none()
                    && label_key(args, macros).is_some() =>
            {
                lifted.label = label_key(args, macros);
            }
            Node::Macro {
                name,
                opt,
                opt2,
                args,
                raw_args,
            } if box_spec(name).is_some() && !macros.overrides(name) => {
                kept.push(Node::Macro {
                    name: name.clone(),
                    opt: opt.clone(),
                    opt2: opt2.clone(),
                    args: args.iter().map(|arg| lift(arg, macros, lifted)).collect(),
                    raw_args: raw_args.clone(),
                });
            }
            Node::Group(inner) => kept.push(Node::Group(lift(inner, macros, lifted))),
            Node::Environment {
                name,
                opt,
                arg,
                raw,
                body,
            } if is_transparent(name, body) => kept.push(Node::Environment {
                name: name.clone(),
                opt: opt.clone(),
                arg: arg.clone(),
                raw: raw.clone(),
                body: lift(body, macros, lifted),
            }),
            other => kept.push(other.clone()),
        }
    }
    kept
}

/// True when the captions in an environment inside a float belong to that
/// float and not to the environment itself.
fn is_transparent(name: &str, body: &[Node]) -> bool {
    let base = name.trim_end_matches('*');
    if TABULAR_ENVS.contains(&base) {
        return false;
    }
    match float_env(base) {
        Some((_, always)) => {
            !has_caption(body)
                || !(always || holds(body, FloatKind::Figure) || holds(body, FloatKind::Table))
        }
        None => true,
    }
}

fn has_caption(nodes: &[Node]) -> bool {
    any(
        nodes,
        &|node| matches!(node, Node::Macro { name, .. } if name == "caption" || name == "captionof"),
    )
}

/// True when `nodes` show a picture or a table, whichever `kind` names.
fn holds(nodes: &[Node], kind: FloatKind) -> bool {
    any(nodes, &|node| match node {
        Node::Macro { name, .. } => kind == FloatKind::Figure && is_picture(name),
        Node::Environment { name, .. } => {
            kind == FloatKind::Table && TABULAR_ENVS.contains(&name.trim_end_matches('*'))
        }
        _ => false,
    })
}

/// True when `test` holds for a node or one inside it.
fn any(nodes: &[Node], test: &dyn Fn(&Node) -> bool) -> bool {
    nodes.iter().any(|node| {
        test(node)
            || match node {
                Node::Group(inner) => any(inner, test),
                Node::Macro { args, .. } => args.iter().any(|arg| any(arg, test)),
                Node::Environment { body, .. } => any(body, test),
                _ => false,
            }
    })
}

/// The key of a `\label` node.
fn own_label(node: &Node, macros: &Macros) -> Option<String> {
    match node {
        Node::Macro { name, args, .. } if name == "label" => label_key(args, macros),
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
