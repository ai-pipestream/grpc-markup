// SPDX-License-Identifier: Apache-2.0

//! Structural walk over LaTeX AST nodes emitting gRPC stream events.

use std::collections::HashMap;

use crate::parse::{Block, Cancel, Emitter, Image, ParseError};
use crate::proto::v1 as pb;
use crate::spans::{Inline, Mark};

use super::flatten::{clean_math, expand_math_raw, flatten_into, flatten_macro, flatten_nodes};
use super::float::{Float, is_sub_float, label_in};
use super::macros::{Flattened, Macros};
use super::parser::{Node, Parser};
use super::table::emit_tabular;
use super::vocab::{
    HEADINGS, MATH_ENVS, TABULAR_ENVS, THEOREM_ENVS, float_env, front_matter_role,
    is_paragraph_break, is_picture, is_structural, layout_env_spec,
};

/// The counter of each enumerate level; LaTeX allows four levels.
const ENUMERATE_COUNTERS: [&str; 4] = ["enumi", "enumii", "enumiii", "enumiv"];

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
        let mut buffer = Inline::default();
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
        let mut claimed: Option<usize> = None;
        for (index, node) in nodes.iter().enumerate() {
            match node {
                Node::Text(text) => {
                    let mut parts = text.split("\n\n");
                    if let Some(first) = parts.next() {
                        buffer.push(first);
                    }
                    for part in parts {
                        self.end_paragraph(buffer, ctx)?;
                        buffer.push(part);
                    }
                }
                Node::Tab => buffer.space(),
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
                } => {
                    self.flush(buffer, ctx)?;
                    self.environment(name, opt.as_deref(), arg.as_deref(), raw, body, ctx)?;
                    self.emit_flattened_notes()?;
                }
            }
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
                let sub_nodes =
                    Parser::with_custom(&expanded, Cancel::default(), &self.macros.defs)
                        .nodes(None);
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
                && let Some(key) = label_key(args, &self.macros)
            {
                self.pending_anchor = Some(key);
            }
            return Ok(());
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
            .map(|arg| flatten_nodes(arg, &self.macros))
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
        if let Some((kind, always)) = float_env(base) {
            return self.float(kind, always, body, ctx);
        }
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
            // The body has no other delimiters.
            "displaymath" | "math" | "dmath" => self.formula(raw, None),
            // Alignment and numbering are in the name of the environment.
            _ if MATH_ENVS.contains(&base) => {
                if raw.trim().is_empty() {
                    return Ok(());
                }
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
            "itemize" => self.list(body, false, None, ctx),
            "enumerate" => self.list(body, true, opt, ctx),
            "description" => self.list(body, false, None, ctx),
            _ if TABULAR_ENVS.contains(&base) => {
                let (body, table, notes) = self.float_table(body);
                emit_tabular(self.emitter, &self.macros, table, &body)?;
                self.emit_notes(notes)
            }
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

    /// An `itemize` / `enumerate` / `description` body: nodes split on
    /// `\item`, each item's runs flushed as list items.
    fn list(
        &mut self,
        body: &[Node],
        enumerated: bool,
        options: Option<&str>,
        ctx: &Ctx,
    ) -> Result<(), ParseError> {
        let depth = ctx.list.map_or(1, |(_, depth)| depth + 1);
        let (leading, items) = split_list_items(body);
        let numbers = if enumerated {
            Some(self.enumerate_numbers(options, &leading, &items))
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
                let mut current = Vec::new();
                if let Some(term) = item.term.as_deref() {
                    current.push(Node::Text(format!("{}: ", term.trim())));
                }
                current.extend(item.nodes.iter().cloned());
                if !current.is_empty() {
                    self.nodes(&current, &item_ctx)?;
                }
            }
            if items.is_empty() && !leading.is_empty() {
                self.nodes(&leading, ctx)?;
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
        items: &[ListItem],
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
                &item.nodes,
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
    fn bibliography(&mut self, body: &[Node]) -> Result<(), ParseError> {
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
    fn flush(&mut self, buffer: &mut Inline, ctx: &Ctx) -> Result<(), ParseError> {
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
        self.emitter.text_block(block)
    }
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
        .map(|arg| flatten_nodes(arg, macros))
        .filter(|key| !key.is_empty())
}

/// The `\label` that follows the node at `index`, skipping only
/// whitespace: `\section{Intro}\label{sec:intro}` anchors the heading, not
/// the text after it. Returns the key and the index it was found at.
fn label_after(nodes: &[Node], index: usize, macros: &Macros) -> Option<(String, usize)> {
    for (at, node) in nodes.iter().enumerate().skip(index + 1) {
        match node {
            Node::Text(text) if text.trim().is_empty() => {}
            Node::Macro { name, args, .. } if name == "label" => {
                return label_key(args, macros).map(|key| (key, at));
            }
            _ => return None,
        }
    }
    None
}

/// One `\item` of a list, with the optional description term.
struct ListItem {
    term: Option<String>,
    nodes: Vec<Node>,
}

/// Split a list body into the nodes before the first `\item` and the items.
fn split_list_items(body: &[Node]) -> (Vec<Node>, Vec<ListItem>) {
    let mut leading = Vec::new();
    let mut items = Vec::new();
    let mut current: Option<ListItem> = None;
    for node in body {
        if let Node::Macro { name, opt, .. } = node
            && name == "item"
        {
            if let Some(item) = current.take() {
                items.push(item);
            }
            current = Some(ListItem {
                term: opt.clone(),
                nodes: Vec::new(),
            });
            continue;
        }
        if let Some(item) = current.as_mut() {
            item.nodes.push(node.clone());
        } else {
            leading.push(node.clone());
        }
    }
    if let Some(item) = current {
        items.push(item);
    }
    (leading, items)
}

/// True when a proof note closes with its own punctuation, quotes aside, so
/// it gets no full stop. A theorem note is closed by its bracket instead.
fn ends_in_punctuation(note: &str) -> bool {
    note.trim_end_matches(['\'', '"', '’', '”', '»'])
        .ends_with(['.', '!', '?', ':', ';', ',', '…', '。', '！', '？', '：'])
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

/// True when nodes hold only inline content.
fn text_only(nodes: &[Node]) -> bool {
    nodes.iter().all(|node| match node {
        Node::Environment { .. } => false,
        Node::Group(inner) => text_only(inner),
        Node::Macro { name, args, .. } => {
            !HEADINGS.iter().any(|(heading, _)| *heading == name)
                && !matches!(
                    name.as_str(),
                    "title" | "author" | "caption" | "captionof" | "footnote"
                )
                && !is_picture(name)
                && !is_sub_float(name)
                && args.iter().all(|arg| text_only(arg))
        }
        _ => true,
    })
}
