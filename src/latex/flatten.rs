// SPDX-License-Identifier: Apache-2.0

//! Flattening LaTeX AST nodes into inline text and spans.

use crate::parse::Cancel;
use crate::proto::v1 as pb;
use crate::spans::{Inline, Mark};

use super::macros::{Flattened, Macros, scan_balanced_brace, scan_balanced_bracket};
use super::parser::{CODE_WITH_COMMANDS, Node, Parser};
use super::siunitx::{quantity_args, quantity_text};
use super::vocab::{
    ASSIGNED, BARE_IGNORED, ESCAPED, INVISIBLE, LITERAL_ARGS, LONGTABLE_MARKS, SPACES, SUB_FLOATS,
    TABULAR_ENVS, VERBATIM_ENVS, accent_named, accented, box_spec, citation_kind,
    front_matter_role, ignored_spec, is_table_color, is_table_rule, is_text_wrapper,
    is_word_separator, symbol, wrapper_mark,
};

/// Nodes flattened to inline text, with the runs they carry recorded.
pub(super) fn flatten_nodes(nodes: &[Node], macros: &Macros) -> String {
    flatten_nodes_at(nodes, macros, 0)
}

/// [`flatten_nodes`] for a key, a path or an address: what a macro of the
/// document puts in it keeps its dashes and quotes too.
pub(super) fn flatten_name(nodes: &[Node], macros: &Macros, depth: usize) -> String {
    let outer = macros.literal.replace(true);
    let name = flatten_nodes_at(nodes, macros, depth);
    macros.literal.set(outer);
    name
}

/// [`flatten_nodes`] at a given expansion depth.
pub(super) fn flatten_nodes_at(nodes: &[Node], macros: &Macros, depth: usize) -> String {
    let mut out = Inline::default();
    flatten_into(nodes, macros, depth, &mut out);
    out.take().0
}

pub(super) fn flatten_into(nodes: &[Node], macros: &Macros, depth: usize, out: &mut Inline) {
    macros.level.set(macros.level.get() + 1);
    flatten_list(nodes, macros, depth, out);
    macros.level.set(macros.level.get() - 1);
}

fn flatten_list(nodes: &[Node], macros: &Macros, depth: usize, out: &mut Inline) {
    for node in nodes {
        match node {
            Node::Text(text) | Node::Cells(text) => out.push(text),
            Node::Group(inner) => flatten_into(inner, macros, depth, out),
            Node::Math { text, .. } => {
                let expanded = expand_math_raw(text, macros);
                out.push_marked(
                    &expanded,
                    Mark::style(pb::SpanStyle::Math).with_raw(&expanded),
                );
            }
            Node::Environment {
                name, body, raw, ..
            } => {
                let base = name.trim_end_matches('*');
                if TABULAR_ENVS.contains(&base) {
                    flatten_table(tabular_cells(body), macros, depth, out);
                } else if VERBATIM_ENVS.contains(&base) {
                    // Code in a cell or a note is a run of its text, on lines
                    // of its own.
                    out.space();
                    out.push_marked(raw.trim(), Mark::style(pb::SpanStyle::Code));
                    out.space();
                } else {
                    let is_code = base == CODE_WITH_COMMANDS;
                    let outer = macros.literal.replace(macros.literal.get() || is_code);
                    if is_code {
                        out.space();
                    }
                    flatten_into(body, macros, depth, out);
                    if is_code {
                        out.space();
                    }
                    macros.literal.set(outer);
                }
            }
            Node::Macro {
                name,
                opt,
                opt2,
                args,
                raw_args,
                ..
            } => {
                flatten_macro(
                    name,
                    opt.as_deref(),
                    opt2.as_deref(),
                    args,
                    raw_args,
                    macros,
                    depth,
                    out,
                );
            }
        }
    }
}

/// The cells of a table inside other text, as words of that text.
fn flatten_table(cells: &[Node], macros: &Macros, depth: usize, out: &mut Inline) {
    for node in cells {
        if let Node::Cells(cells) = node {
            for (at, text) in cells.split('&').enumerate() {
                if at > 0 {
                    out.space();
                }
                out.push(text);
            }
        } else {
            flatten_into(std::slice::from_ref(node), macros, depth, out);
        }
    }
}

/// The cells of a `tabular` body, skipping the leading column specification
/// so a nested table flattened into a cell does not leak `{@{}c@{}}`.
fn tabular_cells(body: &[Node]) -> &[Node] {
    let first = body
        .iter()
        .position(|node| !matches!(node, Node::Text(text) if text.trim().is_empty()));
    match first.and_then(|at| body.get(at).map(|node| (at, node))) {
        Some((at, Node::Group(_))) => &body[at + 1..],
        Some((at, _)) => &body[at..],
        None => &[],
    }
}

/// One macro's inline text and the run it carries.
#[allow(clippy::too_many_arguments)]
pub(super) fn flatten_macro(
    name: &str,
    opt: Option<&str>,
    opt2: Option<&str>,
    args: &[Vec<Node>],
    raw_args: &[String],
    macros: &Macros,
    depth: usize,
    out: &mut Inline,
) {
    // The document's own definition of a name comes before the kernel's.
    if macros.overrides(name) {
        flatten_custom_or_unknown(name, args, raw_args, macros, depth, out);
        return;
    }
    if ESCAPED.contains(&name) {
        out.push(name);
        return;
    }
    if !macros.defines(name) {
        if let Some(accent) = accent_named(name) {
            flatten_accent(accent, name, args, macros, depth, out);
            return;
        }
        if let Some(text) = symbol(name) {
            out.push(text);
            return;
        }
    }
    if SPACES.contains(&name) || is_word_separator(name) {
        out.space();
        return;
    }
    if INVISIBLE.contains(&name)
        || is_table_rule(name)
        || is_table_color(name)
        || LONGTABLE_MARKS.contains(&name)
    {
        return;
    }
    if name == "setcounter" {
        return;
    }
    match name {
        " " | "\\" | "tabularnewline" => out.space(),
        "and" | "And" | "AND" => out.push(", "),
        _ if is_text_wrapper(name) => flatten_text_wrapper(name, args, macros, depth, out),
        _ if citation_kind(name).is_some() => {
            flatten_citation(name, opt, opt2, args, macros, depth, out);
        }
        "url" => flatten_url(args, macros, depth, out),
        "href" => flatten_href(args, macros, depth, out),
        "textcolor" | "colorbox" => {
            if let Some(arg) = args.last() {
                flatten_into(arg, macros, depth, out);
            }
        }
        "ensuremath" => {
            let raw = raw_args.first().map(String::as_str).unwrap_or("");
            let expanded = expand_math_raw(raw, macros);
            if !expanded.is_empty() {
                out.push_marked(
                    &expanded,
                    Mark::style(pb::SpanStyle::Math).with_raw(&expanded),
                );
            }
        }
        "item" => {
            if let Some(term) = opt {
                out.push(term.trim());
                out.push(": ");
            }
        }
        "footnote" | "marginpar" | "thanks" | "altaffiliation" => {
            flatten_footnote(args, macros, depth, out);
        }
        "verb" => {
            let code = raw_args.first().map(String::as_str).unwrap_or("");
            out.push_marked(code, Mark::style(pb::SpanStyle::Code));
        }
        "footnotemark" => {
            let (key, marker) = match opt.map(str::trim).filter(|n| !n.is_empty()) {
                Some(number) => (format!("footnote-{number}"), number.to_owned()),
                None => macros.footnote_key(),
            };
            out.push_marked(
                &marker,
                Mark::reference(&key, pb::ReferenceKind::Footnote)
                    .with_style(pb::SpanStyle::Superscript),
            );
        }
        "footnotetext" => {
            if let Some(arg) = args.first() {
                let text = flatten_nodes_at(arg, macros, depth);
                if !text.is_empty() {
                    let key = macros.footnote_text_key(opt);
                    let note = Flattened::Footnote { key, text };
                    macros.notes.borrow_mut().push(note);
                }
            }
        }
        "texorpdfstring" => {
            if let Some(arg) = args.first() {
                flatten_into(arg, macros, depth, out);
            }
        }
        _ if LITERAL_ARGS.contains(&name) => {
            // An argument before it is the language.
            if let Some(arg) = args.last() {
                let outer = macros.literal.replace(true);
                flatten_into(arg, macros, depth, out);
                macros.literal.set(outer);
            }
        }
        // The arguments before the last are geometry; what follows a front
        // matter macro inside other text is a word of its own.
        _ if box_spec(name).is_some() || matches!(name, "multicolumn" | "multirow") => {
            if let Some(arg) = args.last() {
                flatten_into(arg, macros, depth, out);
            }
        }
        _ if front_matter_role(name).is_some() || SUB_FLOATS.contains(&name) => {
            out.space();
            // `\subfloat[caption]{..}`; the option of `\subcaptionbox` is
            // for the list of figures.
            if let Some(caption) = opt
                && SUB_FLOATS.contains(&name)
                && name != "subcaptionbox"
            {
                flatten_into(&macros.parse(caption), macros, depth, out);
                out.space();
            }
            for arg in args {
                flatten_into(arg, macros, depth, out);
                out.space();
            }
        }
        "caption" | "captionof" if macros.is_claimed(args) => {}
        "caption" | "captionof" => {
            if let Some(arg) = args.last() {
                let mut body = Inline::default();
                flatten_into(arg, macros, depth, &mut body);
                let text = body.take().0;
                if !text.is_empty() {
                    macros.notes.borrow_mut().push(Flattened::Caption(text));
                }
            }
        }
        "label" => {}
        _ if quantity_args(name).is_some() => {
            let text = quantity_text(name, opt, args, macros, depth);
            if !text.is_empty() {
                out.push(&text);
            }
        }
        _ if BARE_IGNORED.contains(&name)
            || ignored_spec(name).is_some()
            || ASSIGNED.contains(&name) => {}
        _ => flatten_custom_or_unknown(name, args, raw_args, macros, depth, out),
    }
}

fn flatten_accent(
    accent: &super::vocab::Accent,
    name: &str,
    args: &[Vec<Node>],
    macros: &Macros,
    depth: usize,
    out: &mut Inline,
) {
    match args.first() {
        Some(base) => {
            let mut letter = Inline::default();
            flatten_into(base, macros, depth, &mut letter);
            out.push(&accented(accent, &letter.take().0));
        }
        None if name == "~" => out.space(),
        None => {}
    }
}

fn flatten_text_wrapper(
    name: &str,
    args: &[Vec<Node>],
    macros: &Macros,
    depth: usize,
    out: &mut Inline,
) {
    let Some(arg) = args.first() else { return };
    match wrapper_mark(name) {
        Some(mark) => {
            // What a macro puts in typewriter text keeps its dashes too.
            let outer = macros
                .literal
                .replace(macros.literal.get() || name == "texttt");
            out.open(mark);
            flatten_into(arg, macros, depth, out);
            out.close();
            macros.literal.set(outer);
        }
        None => flatten_into(arg, macros, depth, out),
    }
}

fn flatten_citation(
    name: &str,
    opt: Option<&str>,
    opt2: Option<&str>,
    args: &[Vec<Node>],
    macros: &Macros,
    depth: usize,
    out: &mut Inline,
) {
    let kind = citation_kind(name).expect("just matched");
    let Some(arg) = args.first() else { return };
    let flatten_note = |raw: &str| {
        let note_nodes = Parser::with_custom(raw, Cancel::default(), &macros.defs).nodes(None);
        flatten_nodes_at(&note_nodes, macros, depth)
            .trim()
            .to_owned()
    };
    let keys = flatten_name(arg, macros, depth);
    if keys.trim_matches([',', ' ']).is_empty() {
        return;
    }
    let (prenote, postnote) = match (opt, opt2) {
        (Some(pre), Some(post)) => (flatten_note(pre), flatten_note(post)),
        (Some(post), None) => (String::new(), flatten_note(post)),
        (None, _) => (String::new(), String::new()),
    };
    if !prenote.is_empty() {
        out.push(&prenote);
        out.push(" ");
    }
    let mut emitted = false;
    for key in keys.split(',').map(str::trim).filter(|k| !k.is_empty()) {
        if emitted {
            out.push(", ");
        }
        emitted = true;
        out.push_marked(key, Mark::reference(key, kind));
    }
    if !postnote.is_empty() {
        if emitted {
            out.push(", ");
        }
        out.push(&postnote);
    }
}

fn flatten_url(args: &[Vec<Node>], macros: &Macros, depth: usize, out: &mut Inline) {
    if let Some(arg) = args.first() {
        let url = flatten_name(arg, macros, depth);
        if !url.is_empty() {
            out.open_link(&url, None);
            out.push(&url);
            out.close_link();
        }
    }
}

fn flatten_href(args: &[Vec<Node>], macros: &Macros, depth: usize, out: &mut Inline) {
    let url = args.first().map(|arg| flatten_name(arg, macros, depth));
    let display = args.get(1).map(|arg| flatten_nodes_at(arg, macros, depth));
    match (display, url) {
        (Some(display), Some(url)) if !display.is_empty() && !url.is_empty() => {
            out.open_link(&url, None);
            out.push(&display);
            out.close_link();
        }
        (Some(text), _) | (_, Some(text)) => out.push(&text),
        _ => {}
    }
}

fn flatten_footnote(args: &[Vec<Node>], macros: &Macros, depth: usize, out: &mut Inline) {
    if let Some(arg) = args.first() {
        let mut body = Inline::default();
        flatten_into(arg, macros, depth, &mut body);
        let text = body.take().0;
        if !text.is_empty() {
            let (key, marker) = macros.footnote_key();
            out.push_marked(
                &marker,
                Mark::reference(&key, pb::ReferenceKind::Footnote)
                    .with_style(pb::SpanStyle::Superscript),
            );
            macros
                .notes
                .borrow_mut()
                .push(Flattened::Footnote { key, text });
        }
    }
}

fn flatten_custom_or_unknown(
    name: &str,
    args: &[Vec<Node>],
    raw_args: &[String],
    macros: &Macros,
    depth: usize,
    out: &mut Inline,
) {
    if macros.defs.contains_key(name) {
        if let Some((expanded, _guard)) = macros.try_expand(name, raw_args) {
            let nodes = macros.parse_expansion(&expanded);
            flatten_into(&nodes, macros, depth + 1, out);
        }
        for arg in args {
            flatten_into(arg, macros, depth, out);
        }
        return;
    }
    macros.unmapped.borrow_mut().record(name);
    let accent_base = accent_named(name).is_some();
    for arg in args {
        flatten_into(arg, macros, depth, out);
        if !accent_base {
            out.space();
        }
    }
}

/// Expand custom macros inside raw LaTeX math text while preserving built-in TeX math commands.
pub(super) fn expand_math_raw(text: &str, macros: &Macros) -> String {
    if macros.defs.is_empty() || !text.contains('\\') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(hit) = rest.find('\\') {
        out.push_str(&rest[..hit]);
        let after_slash = &rest[hit + 1..];
        let Some(first) = after_slash.chars().next() else {
            out.push('\\');
            rest = "";
            break;
        };
        if !first.is_ascii_alphabetic() {
            out.push('\\');
            out.push(first);
            rest = &after_slash[first.len_utf8()..];
            continue;
        }
        let letters = after_slash
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .count();
        let name = &after_slash[..letters];
        let tail = &after_slash[letters..];
        if let Some(spec) = macros.defs.get(name) {
            let (raw_args, after_call) = take_math_raw_args(tail, spec);
            if let Some((expanded, _guard)) = macros.try_expand(name, &raw_args) {
                out.push_str(&expand_math_raw(&expanded, macros));
            } else {
                out.push('\\');
                out.push_str(name);
            }
            rest = after_call;
        } else {
            out.push('\\');
            out.push_str(name);
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

fn take_math_raw_args<'a>(
    mut tail: &'a str,
    spec: &super::macros::CustomMacro,
) -> (Vec<String>, &'a str) {
    let mut raw_args = Vec::new();
    if let Some(default_val) = spec.opt_default.as_deref() {
        let trimmed = tail.trim_start_matches([' ', '\t']);
        if trimmed.starts_with('[')
            && let Some((opt_val, after_opt)) = scan_balanced_bracket(trimmed)
        {
            raw_args.push(opt_val.to_owned());
            tail = after_opt;
        } else {
            raw_args.push(default_val.to_owned());
        }
    }
    let needed = usize::from(spec.num_args).saturating_sub(raw_args.len());
    for _ in 0..needed {
        let trimmed = tail.trim_start_matches([' ', '\t']);
        if trimmed.starts_with('{')
            && let Some((inner, after_brace)) = scan_balanced_brace(trimmed)
        {
            raw_args.push(inner.to_owned());
            tail = after_brace;
        } else if let Some(after_slash) = trimmed.strip_prefix('\\') {
            let Some(first) = after_slash.chars().next() else {
                break;
            };
            let len = if first.is_ascii_alphabetic() {
                after_slash
                    .chars()
                    .take_while(char::is_ascii_alphabetic)
                    .count()
            } else {
                first.len_utf8()
            };
            raw_args.push(trimmed[..1 + len].to_owned());
            tail = &after_slash[len..];
        } else if let Some(ch) = trimmed
            .chars()
            .next()
            .filter(|c| !c.is_whitespace() && *c != '}')
        {
            raw_args.push(ch.to_string());
            tail = &trimmed[ch.len_utf8()..];
        } else {
            break;
        }
    }
    (raw_args, tail)
}

/// A formula body cleaned: `\label{...}` lifted out, delimiters trimmed.
pub(super) fn clean_math(text: &str, macros: &Macros) -> (String, Option<String>) {
    let mut out = String::with_capacity(text.len());
    let mut label = None;
    let mut rest = text;
    while let Some(hit) = rest.find("\\label") {
        out.push_str(&rest[..hit]);
        let after = rest[hit + 6..].trim_start();
        if let Some(braced) = after.strip_prefix('{') {
            match braced.find('}') {
                Some(close) => {
                    if label.is_none() {
                        let key = braced[..close].trim();
                        if !key.is_empty() {
                            label = Some(key.to_owned());
                        }
                    }
                    rest = &braced[close + 1..];
                }
                None => {
                    rest = "";
                }
            }
        } else {
            out.push_str("\\label");
            rest = &rest[hit + 6..];
        }
    }
    out.push_str(rest);
    let expanded = expand_math_raw(out.trim(), macros);
    (expanded.trim().to_owned(), label)
}
