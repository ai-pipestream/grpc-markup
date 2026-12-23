// SPDX-License-Identifier: Apache-2.0

//! Structural walk over LaTeX AST nodes emitting gRPC stream events.

use std::collections::HashMap;

use crate::parse::{Block, Emitter, Image, ParseError};
use crate::proto::v1 as pb;
use crate::spans::{Inline, Mark};

use super::flatten::{
    clean_math, expand_math_raw, flatten_into, flatten_macro, flatten_name, flatten_nodes,
};
use super::float::{Float, is_sub_float, label_in, stated_kind, stated_type};
use super::macros::{Flattened, Macros, scan_balanced_brace};
use super::parser::Node;
use super::shows::Shows;
use super::vocab::{
    HEADINGS, MATH_ENVS, TABULAR_ENVS, THEOREM_ENVS, float_env, front_matter_role,
    is_paragraph_break, is_picture, is_structural, layout_env_spec, takes_a_name,
};

mod list;

/// What the surrounding structure makes of a flushed text run.
#[derive(Clone, Default)]
pub(super) struct Ctx {
    /// How many `quote` / `quotation` / `verse` environments are open. A
    /// quotation inside a quotation is depth 2; zero is not a quotation.
    quote: u32,
    /// Inside a list item: every flushed run is a list item at this depth.
    list: Option<(bool, u32)>,
    /// The printed number of the current enumerate item, when it differs
    /// from the item's position in the list.
    marker: Option<String>,
}

/// The mapping walk over parsed nodes.
pub(super) struct Walk<'w, 'e> {
    pub(super) emitter: &'w mut Emitter<'e>,
    pub(super) macros: Macros,
    pub(super) title_taken: bool,
    /// A `\label` seen inside running text, waiting for the block that
    /// text becomes.
    pub(super) pending_anchor: Option<String>,
    /// The floats being walked, outermost first. A caption and a label
    /// name the float itself, so they wait here for its picture or table.
    pub(super) floats: Vec<Float>,
    /// Nesting depth of the enumerate being walked, 0 outside any.
    pub(super) enumerate_depth: u32,
    /// Last printed number of the most recent enumerate at each level,
    /// which enumitem's `resume` continues.
    pub(super) enumerate_last: [i64; 4],
    /// Last printed number of each enumitem series, by name.
    pub(super) enumerate_series: HashMap<String, i64>,
}

impl Walk<'_, '_> {
    /// Process a node run: buffer inline content, flush at block boundaries.
    pub(super) fn nodes(&mut self, nodes: &[Node], ctx: &Ctx) -> Result<(), ParseError> {
        self.nodes_after("", nodes, ctx)
    }

    /// [`Self::nodes`] with `lead` as the first text.
    fn nodes_after(&mut self, lead: &str, nodes: &[Node], ctx: &Ctx) -> Result<(), ParseError> {
        let mut buffer = Inline::default();
        buffer.push(lead);
        self.walk_nodes_into(nodes, ctx, &mut buffer)?;
        self.flush(&mut buffer, ctx)?;
        self.emit_flattened_notes()
    }

    fn walk_nodes_into(
        &mut self,
        nodes: &[Node],
        ctx: &Ctx,
        buffer: &mut Inline,
    ) -> Result<(), ParseError> {
        self.macros.level.set(self.macros.level.get() + 1);
        let result = self.walk_list(nodes, ctx, buffer);
        self.macros.level.set(self.macros.level.get() - 1);
        result
    }

    fn walk_list(
        &mut self,
        nodes: &[Node],
        ctx: &Ctx,
        buffer: &mut Inline,
    ) -> Result<(), ParseError> {
        let mut claimed: Option<usize> = None;
        for (index, node) in nodes.iter().enumerate() {
            match node {
                Node::Text(text) => self.running_text(text, buffer, ctx)?,
                Node::Cells(cells) => {
                    for (at, text) in cells.split('&').enumerate() {
                        if at > 0 {
                            buffer.space();
                        }
                        self.running_text(text, buffer, ctx)?;
                    }
                }
                Node::Group(inner) => {
                    if text_only(inner) {
                        flatten_into(inner, &self.macros, 0, buffer);
                    } else {
                        self.flush(buffer, ctx)?;
                        self.walk_nodes_into(inner, ctx, buffer)?;
                        self.flush(buffer, ctx)?;
                        self.emit_flattened_notes()?;
                    }
                }
                Node::Math { display, text } => {
                    if *display {
                        self.flush(buffer, ctx)?;
                        self.formula(text, None)?;
                    } else {
                        let expanded = expand_math_raw(text, &self.macros);
                        buffer.push_marked(
                            &expanded,
                            Mark::style(pb::SpanStyle::Math).with_raw(&expanded),
                        );
                    }
                }
                Node::Macro {
                    name,
                    opt,
                    opt2,
                    args,
                    raw_args,
                    ..
                } => self.walk_macro_node(
                    nodes,
                    index,
                    &mut claimed,
                    name,
                    opt.as_deref(),
                    opt2.as_deref(),
                    args,
                    raw_args,
                    ctx,
                    buffer,
                )?,
                Node::Environment {
                    name,
                    opt,
                    arg,
                    raw,
                    body,
                    shows,
                } => {
                    self.flush(buffer, ctx)?;
                    let kind = float_env(name.trim_end_matches('*'));
                    if let Some((kind, scope)) = kind {
                        self.float(kind, scope, *shows, body, ctx)?;
                    } else {
                        self.environment(name, opt.as_deref(), arg.as_deref(), raw, body, ctx)?;
                    }
                    self.emit_flattened_notes()?;
                }
            }
        }
        Ok(())
    }

    /// Text of a paragraph, or of several with blank lines between them.
    fn running_text(
        &mut self,
        text: &str,
        buffer: &mut Inline,
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let mut parts = text.split("\n\n");
        if let Some(first) = parts.next() {
            buffer.push(first);
        }
        for part in parts {
            self.end_paragraph(buffer, ctx)?;
            buffer.push(part);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_macro_node(
        &mut self,
        nodes: &[Node],
        index: usize,
        claimed: &mut Option<usize>,
        name: &str,
        opt: Option<&str>,
        opt2: Option<&str>,
        args: &[Vec<Node>],
        raw_args: &[String],
        ctx: &Ctx,
        buffer: &mut Inline,
    ) -> Result<(), ParseError> {
        if self.macros.overrides(name) {
            if let Some(expanded) = self.macros.enter_expansion(name, raw_args) {
                let sub_nodes = self.macros.parse_expansion(&expanded);
                let res = self.walk_nodes_into(&sub_nodes, ctx, buffer);
                self.macros.exit_expansion(name);
                res?;
            }
            for arg in args {
                flatten_into(arg, &self.macros, 0, buffer);
            }
            return Ok(());
        }
        if name == "label" {
            if *claimed != Some(index)
                && !self.macros.is_claimed(args)
                && let Some(key) = label_key(args, &self.macros)
            {
                self.pending_anchor = Some(key);
            }
            return Ok(());
        }
        if matches!(name, "caption" | "captionof") && self.macros.is_claimed(args) {
            return self.step_over_caption(args, buffer, ctx);
        }
        if is_paragraph_break(name) {
            return self.end_paragraph(buffer, ctx);
        }
        if name == "setcounter" {
            return Ok(());
        }
        if is_sub_float(name) {
            self.flush(buffer, ctx)?;
            self.sub_float(name, opt, args, ctx)?;
            return self.emit_flattened_notes();
        }
        if name == "email" && !buffer.is_empty() {
            // An address in a sentence, not the front matter.
            args.iter()
                .for_each(|arg| flatten_into(arg, &self.macros, 0, buffer));
            return Ok(());
        }
        if is_structural(name) {
            let found = label_after(nodes, index, &self.macros);
            *claimed = found.as_ref().map(|(_, at)| *at);
            let mut anchor = found.map(|(key, _)| key);
            if matches!(name, "footnote" | "marginpar") {
                let (key, marker) = self.footnote_key();
                let key = anchor.clone().unwrap_or(key);
                buffer.push_marked(
                    &marker,
                    Mark::reference(&key, pb::ReferenceKind::Footnote)
                        .with_style(pb::SpanStyle::Superscript),
                );
                anchor = Some(key);
            }
            if name == "footnotetext" {
                anchor = Some(self.macros.footnote_text_key(opt));
            }
            self.flush(buffer, ctx)?;
            self.structural(name, opt, args, anchor)?;
            self.emit_flattened_notes()?;
        } else if let Some(content) = args.last().filter(|content| !text_only(content)) {
            // A picture or a table in a box or a styled argument.
            self.flush(buffer, ctx)?;
            self.nodes(content, ctx)?;
        } else {
            flatten_macro(name, opt, opt2, args, raw_args, &self.macros, 0, buffer);
        }
        Ok(())
    }

    /// Emit the parts of a front matter macro, split at `\and`, each as a
    /// block with its `role`. The footnotes met in a part (`\thanks`,
    /// `\altaffiliation`) follow it, and a macro of another role inside it,
    /// such as the `\email` of an institute, gets a block of its own.
    pub(super) fn front_matter(
        &mut self,
        role: &str,
        opt: Option<&str>,
        nodes: &[Node],
    ) -> Result<(), ParseError> {
        let marker = opt.map(|raw| {
            let nodes = self.macros.parse(raw);
            flatten_nodes(&nodes, &self.macros)
        });
        let marker = marker.filter(|marker| is_marker(marker));
        for segment in split_on_and(nodes) {
            let mut inline = Inline::default();
            if role != "author"
                && let Some(marker) = &marker
            {
                inline.push(&format!("[{marker}] "));
            }
            for node in segment {
                match node {
                    Node::Macro {
                        name, opt, args, ..
                    } if front_matter_role(name).is_some() && !self.macros.overrides(name) => {
                        self.front_matter_block(role, &mut inline)?;
                        let inner = front_matter_role(name).expect("just matched");
                        for arg in args {
                            self.front_matter(inner, opt.as_deref(), arg)?;
                        }
                    }
                    other => {
                        flatten_into(std::slice::from_ref(other), &self.macros, 0, &mut inline);
                    }
                }
            }
            if role == "author"
                && !inline.is_empty()
                && let Some(marker) = &marker
            {
                inline.push(&format!(" [{marker}]"));
            }
            self.front_matter_block(role, &mut inline)?;
        }
        Ok(())
    }

    fn front_matter_block(&mut self, role: &str, inline: &mut Inline) -> Result<(), ParseError> {
        let (text, spans) = inline.take();
        if !text.is_empty() {
            self.emitter.text_block(Block {
                label: pb::BlockLabel::Paragraph,
                role: role.to_owned(),
                text,
                spans,
                ..Block::default()
            })?;
        }
        self.emit_flattened_notes()
    }

    /// Emit the footnotes and captions the flattener met inside text it
    /// folded into one block (a heading, a cell, a styled argument), each as
    /// its own block after that one, as a footnote the paragraph walk meets
    /// is.
    fn emit_flattened_notes(&mut self) -> Result<(), ParseError> {
        let notes = self.macros.notes.take();
        self.emit_notes(notes)
    }

    pub(super) fn emit_notes(&mut self, notes: Vec<Flattened>) -> Result<(), ParseError> {
        for note in notes {
            match note {
                Flattened::Footnote { key, text } => self.emitter.text_block(Block {
                    label: pb::BlockLabel::Footnote,
                    text,
                    anchor_id: Some(key),
                    ..Block::default()
                })?,
                Flattened::Caption(text) => self.emitter.text_block(Block {
                    label: pb::BlockLabel::Caption,
                    text,
                    ..Block::default()
                })?,
            }
        }
        Ok(())
    }

    /// One structural macro.
    fn structural(
        &mut self,
        name: &str,
        opt: Option<&str>,
        args: &[Vec<Node>],
        anchor: Option<String>,
    ) -> Result<(), ParseError> {
        let anchor = anchor.or_else(|| args.last().and_then(|arg| label_in(arg, &self.macros)));
        if name == "author" || front_matter_role(name).is_some() {
            let role = front_matter_role(name).unwrap_or(name);
            return args
                .iter()
                .try_for_each(|arg| self.front_matter(role, opt, arg));
        }
        let arg_text = args
            .last()
            .map(|arg| {
                if takes_a_name(name) {
                    flatten_name(arg, &self.macros, 0)
                } else {
                    flatten_nodes(arg, &self.macros)
                }
            })
            .unwrap_or_default();
        if let Some((_, level)) = HEADINGS.iter().find(|(heading, _)| *heading == name) {
            if arg_text.is_empty() {
                return Ok(());
            }
            return self.emitter.text_block(Block {
                label: pb::BlockLabel::SectionHeader,
                text: arg_text,
                level: Some(*level),
                anchor_id: anchor,
                ..Block::default()
            });
        }
        match name {
            "title" => self.emit_title(arg_text),
            "date" if !arg_text.is_empty() => self.emitter.text_block(Block {
                label: pb::BlockLabel::Paragraph,
                role: name.to_owned(),
                text: arg_text,
                ..Block::default()
            }),
            "caption" | "captionof" if !arg_text.is_empty() => self.emitter.text_block(Block {
                label: pb::BlockLabel::Caption,
                role: match stated_type(name, args, &self.macros) {
                    Some(stated) if stated_kind(&stated).is_none() => stated,
                    _ => String::new(),
                },
                text: arg_text,
                anchor_id: anchor,
                ..Block::default()
            }),
            "footnote" | "footnotetext" | "marginpar" if !arg_text.is_empty() => {
                self.emitter.text_block(Block {
                    label: pb::BlockLabel::Footnote,
                    text: arg_text,
                    anchor_id: anchor,
                    ..Block::default()
                })
            }
            "includegraphics" if !arg_text.is_empty() => self.float_image(Image {
                src: arg_text,
                width: graphics_option(opt, "width"),
                height: graphics_option(opt, "height"),
                anchor_id: anchor,
                ..Image::default()
            }),
            _ if is_picture(name) && !arg_text.is_empty() => {
                // `\epsfig{file=a.eps,width=5cm}` holds path and size in one
                // argument; the other old forms hold the path alone.
                let option = |key| graphics_option(Some(&arg_text), key);
                self.float_image(Image {
                    src: option("file")
                        .or_else(|| option("figure"))
                        .unwrap_or_else(|| arg_text.clone()),
                    width: option("width"),
                    height: option("height"),
                    anchor_id: anchor,
                    ..Image::default()
                })
            }
            "input" | "include" => {
                self.emitter.warn(
                    pb::WarningCode::UnmappedConstruct,
                    &format!("\\{name} is not resolved; this service reads no files"),
                );
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn emit_title(&mut self, arg_text: String) -> Result<(), ParseError> {
        if arg_text.is_empty() {
            return Ok(());
        }
        if self.title_taken {
            self.emitter.text_block(Block {
                label: pb::BlockLabel::Paragraph,
                role: "title".to_owned(),
                text: arg_text,
                ..Block::default()
            })
        } else {
            self.title_taken = true;
            self.emitter.text_block(Block {
                label: pb::BlockLabel::Title,
                text: arg_text,
                ..Block::default()
            })
        }
    }

    /// One environment.
    fn environment(
        &mut self,
        name: &str,
        opt: Option<&str>,
        arg: Option<&str>,
        raw: &str,
        body: &[Node],
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let base = name.trim_end_matches('*');
        if layout_env_spec(name)
            .or_else(|| layout_env_spec(base))
            .is_some()
        {
            return self.nodes(body, ctx);
        }
        match base {
            "document" | "subequations" => self.nodes(body, ctx),
            "abstract" => {
                self.emitter.text_block(Block {
                    label: pb::BlockLabel::SectionHeader,
                    role: "abstract".to_owned(),
                    text: "Abstract".to_owned(),
                    level: Some(1),
                    ..Block::default()
                })?;
                self.nodes(body, ctx)
            }
            _ if MATH_ENVS.contains(&base) && only_names(raw) => Ok(()),
            // The body has no other delimiters.
            "displaymath" | "math" | "dmath" => self.formula(raw, None),
            // Alignment and numbering are in the name of the environment.
            _ if MATH_ENVS.contains(&base) => {
                self.formula(&format!("\\begin{{{name}}}{raw}\\end{{{name}}}"), None)
            }
            _ if self.macros.theorems.contains_key(base) || THEOREM_ENVS.contains(&base) => {
                self.emit_theorem_lead(base, opt, false)?;
                self.nodes(body, ctx)
            }
            "proof" => {
                self.emit_theorem_lead("proof", opt, true)?;
                self.nodes(body, ctx)
            }
            "quote" | "quotation" | "verse" => {
                let quoted = Ctx {
                    quote: ctx.quote + 1,
                    list: ctx.list,
                    marker: ctx.marker.clone(),
                };
                self.nodes(body, &quoted)
            }
            "enumerate" | "compactenum" | "asparaenum" | "inparaenum" => {
                self.list(body, true, opt, ctx)
            }
            "itemize" | "compactitem" | "asparaitem" | "inparaitem" | "description"
            | "compactdesc" | "asparadesc" | "inparadesc" => self.list(body, false, None, ctx),
            _ if TABULAR_ENVS.contains(&base) => self.tabular(body),
            "verbatim" | "lstlisting" | "minted" => self.emit_code_env(base, opt, arg, raw),
            "tikzpicture" => self.emit_tikz_env(raw),
            "thebibliography" => {
                self.emitter.text_block(Block {
                    label: pb::BlockLabel::SectionHeader,
                    role: "bibliography".to_owned(),
                    text: "References".to_owned(),
                    level: Some(1),
                    ..Block::default()
                })?;
                self.bibliography(body)
            }
            "filecontents" => Ok(()),
            _ => {
                self.emitter.warn(
                    pb::WarningCode::UnmappedConstruct,
                    &format!("environment `{base}` has no mapping; its body was kept"),
                );
                if let Some(note) = opt.filter(|opt| !is_layout_option(opt)) {
                    let note = self.macros.parse(note);
                    self.nodes(&note, ctx)?;
                }
                if body
                    .iter()
                    .any(|node| matches!(node, Node::Macro { name, .. } if name == "item"))
                {
                    return self.list(body, false, None, ctx);
                }
                self.nodes(body, ctx)
            }
        }
    }

    fn emit_code_env(
        &mut self,
        base: &str,
        opt: Option<&str>,
        arg: Option<&str>,
        raw: &str,
    ) -> Result<(), ParseError> {
        let text = trim_code_body(raw);
        if text.is_empty() {
            return Ok(());
        }
        let language = code_environment_language(base, opt, arg);
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Code,
            text: text.to_owned(),
            language,
            ..Block::default()
        })
    }

    fn emit_tikz_env(&mut self, raw: &str) -> Result<(), ParseError> {
        let text = raw.trim_matches('\n');
        if text.is_empty() {
            return Ok(());
        }
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Code,
            text: text.to_owned(),
            language: Some("tikz".to_owned()),
            ..Block::default()
        })
    }

    /// A display formula, cleaned. Its own `\label` is the anchor an
    /// `\eqref` resolves to, rather than something the cleaning deletes.
    fn formula(&mut self, raw: &str, anchor: Option<String>) -> Result<(), ParseError> {
        let (text, label) = clean_math(raw, &self.macros);
        if text.is_empty() {
            return Ok(());
        }
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Formula,
            text,
            anchor_id: anchor.or(label),
            ..Block::default()
        })
    }

    /// The anchor a footnote body carries when the source names none, and
    /// the marker its reference leaves in the text.
    fn footnote_key(&mut self) -> (String, String) {
        self.macros.footnote_key()
    }

    /// A theorem or proof lead-in: the environment name, plus an optional
    /// note, with the formatting LaTeX prints (`Theorem.` bold, `Proof.`
    /// italic) rather than Markdown markers in the text.
    fn emit_theorem_lead(
        &mut self,
        base: &str,
        opt: Option<&str>,
        proof: bool,
    ) -> Result<(), ParseError> {
        let note = opt
            .map(|raw| flatten_nodes(&self.macros.parse(raw), &self.macros))
            .filter(|text| !text.is_empty());
        let text = if proof {
            match note {
                Some(note) if ends_in_punctuation(&note) => note,
                Some(note) => format!("{note}."),
                None => "Proof.".to_owned(),
            }
        } else {
            // The document's own title for the environment, or its name.
            let title = self
                .macros
                .theorems
                .get(base)
                .map(|title| flatten_nodes(&self.macros.parse(title), &self.macros))
                .filter(|title| !title.is_empty());
            let mut lead = title.unwrap_or_else(|| base.to_owned());
            if let Some(first) = lead.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            match note {
                Some(note) => format!("{lead} ({note})."),
                None => format!("{lead}."),
            }
        };
        let mut inline = Inline::default();
        inline.open(Mark::style(if proof {
            pb::SpanStyle::Italic
        } else {
            pb::SpanStyle::Bold
        }));
        inline.push(&text);
        inline.close();
        let (text, spans) = inline.take();
        self.emitter.text_block(Block {
            label: pb::BlockLabel::Paragraph,
            role: base.to_owned(),
            text,
            spans,
            ..Block::default()
        })
    }

    /// End the paragraph at a blank line or `\par`. With no text to end,
    /// TeX ignores the break, and a label before it still belongs to the
    /// text that follows.
    fn end_paragraph(&mut self, buffer: &mut Inline, ctx: &Ctx) -> Result<(), ParseError> {
        if buffer.is_empty() {
            return Ok(());
        }
        self.flush(buffer, ctx)
    }

    /// Flush the inline buffer as one block, labelled by context.
    pub(super) fn flush(&mut self, buffer: &mut Inline, ctx: &Ctx) -> Result<(), ParseError> {
        let hyperlink = buffer.hyperlink();
        let (text, spans) = buffer.take();
        if text.is_empty() {
            self.pending_anchor = None;
            return Ok(());
        }
        let anchor = self.pending_anchor.take();
        let block = if let Some((enumerated, depth)) = ctx.list {
            Block {
                label: pb::BlockLabel::ListItem,
                text,
                enumerated,
                marker: ctx.marker.clone(),
                list_depth: Some(depth),
                hyperlink,
                spans,
                anchor_id: anchor,
                quote_depth: (ctx.quote > 0).then_some(ctx.quote),
                ..Block::default()
            }
        } else {
            Block {
                label: if ctx.quote > 0 {
                    pb::BlockLabel::Quote
                } else {
                    pb::BlockLabel::Paragraph
                },
                text,
                hyperlink,
                spans,
                anchor_id: anchor,
                quote_depth: (ctx.quote > 0).then_some(ctx.quote),
                ..Block::default()
            }
        };
        self.emitter.text_block(block)?;
        // A footnote met in this text follows it, not a later one.
        self.emit_flattened_notes()
    }
}

/// True for the body of a formula that is blank but for its `\label`s.
fn only_names(raw: &str) -> bool {
    let mut rest = raw.trim_start();
    while let Some(label) = rest.strip_prefix("\\label") {
        let Some((_, tail)) = scan_balanced_brace(label.trim_start()) else {
            return false;
        };
        rest = tail.trim_start();
    }
    rest.is_empty()
}

/// True for the separators between authors; the capital forms are those of
/// conference styles.
fn is_author_break(name: &str) -> bool {
    matches!(name, "and" | "And" | "AND")
}

/// Split an `\author{...}` node list on top-level `\and` separators.
fn split_on_and(nodes: &[Node]) -> Vec<&[Node]> {
    let mut segments = Vec::new();
    let mut start = 0usize;
    for (index, node) in nodes.iter().enumerate() {
        if matches!(node, Node::Macro { name, .. } if is_author_break(name)) {
            segments.push(&nodes[start..index]);
            start = index + 1;
        }
    }
    segments.push(&nodes[start..]);
    segments
}

/// Strip leading blank lines and trailing newlines from verbatim/code bodies
/// without stripping indentation on the first code line.
fn trim_code_body(mut raw: &str) -> &str {
    while let Some(nl) = raw.find('\n') {
        if raw[..nl].trim().is_empty() {
            raw = &raw[nl + 1..];
        } else {
            break;
        }
    }
    raw.trim_end_matches(['\r', '\n'])
}

/// Extract the declared language for `minted` (`{lang}`) or `lstlisting`
/// (`[..., language={[Dialect]Base}]`), preserving upstream casing/names.
fn code_environment_language(base: &str, opt: Option<&str>, arg: Option<&str>) -> Option<String> {
    if base == "minted" {
        return arg
            .map(str::trim)
            .filter(|lang| !lang.is_empty())
            .map(str::to_owned);
    }
    if base != "lstlisting" {
        return None;
    }
    let options = opt?;
    let value = split_top_level_commas(options)
        .into_iter()
        .find_map(|entry| {
            let (key, val) = entry.split_once('=')?;
            key.trim()
                .eq_ignore_ascii_case("language")
                .then(|| val.trim())
        })?;
    let inner = value
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(value)
        .trim();
    if inner.is_empty() {
        return None;
    }
    if let Some(after_open) = inner.strip_prefix('[')
        && let Some((dialect, rest)) = after_open.split_once(']')
    {
        let dialect = dialect.trim().to_ascii_lowercase();
        let lang = rest.trim().to_ascii_lowercase();
        return Some(match (dialect.as_str(), lang.as_str()) {
            ("sharp", "c") => "C#".to_owned(),
            ("objective", "c") => "ObjectiveC".to_owned(),
            ("visual", "basic") => "VisualBasic".to_owned(),
            _ => rest.trim().to_owned(),
        });
    }
    Some(inner.to_owned())
}

/// Split `s` on commas outside `{...}` and `[...]`.
fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut start = 0usize;
    for (index, c) in s.char_indices() {
        match c {
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            '[' if brace_depth == 0 => bracket_depth += 1,
            ']' if brace_depth == 0 => bracket_depth = bracket_depth.saturating_sub(1),
            ',' if brace_depth == 0 && bracket_depth == 0 => {
                parts.push(&s[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// True for the marker that ties an author to an affiliation (`1`, `a,b`)
/// or an ORCID, as opposed to a short form of the name.
fn is_marker(text: &str) -> bool {
    text.chars().any(|c| c.is_ascii_digit())
        || (!text.is_empty() && text.split(',').all(|part| is_letter(part.trim())))
}

fn is_letter(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(char::is_alphabetic) && chars.next().is_none()
}

/// True when the bracket of an environment places it (`[htbp]`) or sets
/// `key=value` options, and is not a note the reader sees.
fn is_layout_option(opt: &str) -> bool {
    opt.contains('=') || opt.trim().chars().all(|c| "htbpH!".contains(c))
}

/// One key of an `\includegraphics` option list, verbatim.
///
/// The list is `key=value` pairs separated by commas, and the value is
/// whatever the author wrote: `5cm`, `0.8\textwidth`, `120`. Nothing is
/// converted, because a length in a TeX unit or in a macro the preamble
/// defines is not a number this fold can honestly produce.
fn graphics_option(options: Option<&str>, key: &str) -> Option<String> {
    options?.split(',').find_map(|option| {
        let (name, value) = option.split_once('=')?;
        (name.trim().eq_ignore_ascii_case(key))
            .then(|| value.trim())
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    })
}

/// The `\label` key of a label macro's argument.
pub(super) fn label_key(args: &[Vec<Node>], macros: &Macros) -> Option<String> {
    args.first()
        .map(|arg| flatten_name(arg, macros, 0))
        .filter(|key| !key.is_empty())
}

/// The `\label` that follows the node at `index`, skipping only
/// whitespace: `\section{Intro}\label{sec:intro}` anchors the heading, not
/// the text after it. Returns the key and the index it was found at.
fn label_after(nodes: &[Node], index: usize, macros: &Macros) -> Option<(String, usize)> {
    for (at, node) in nodes.iter().enumerate().skip(index + 1) {
        match node {
            Node::Text(text) if text.trim().is_empty() => {}
            Node::Macro { name, args, .. }
                if matches!(name.as_str(), "label" | "caption" | "captionof")
                    && macros.is_claimed(args) => {}
            Node::Macro { name, args, .. } if name == "label" => {
                return label_key(args, macros).map(|key| (key, at));
            }
            _ => return None,
        }
    }
    None
}

/// True when a proof note closes with its own punctuation, quotes aside, so
/// it gets no full stop. A theorem note is closed by its bracket instead.
fn ends_in_punctuation(note: &str) -> bool {
    note.trim_end_matches(['\'', '"', '’', '”', '»'])
        .ends_with(['.', '!', '?', ':', ';', ',', '…', '。', '！', '？', '：'])
}

/// True when nodes hold only inline content.
fn text_only(nodes: &[Node]) -> bool {
    !Shows::any(nodes, Shows::BLOCK)
}
