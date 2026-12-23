// SPDX-License-Identifier: Apache-2.0

//! Tolerant recursive-descent LaTeX parser.

use std::collections::HashMap;
#[cfg(test)]
use std::sync::OnceLock;

use crate::parse::{Cancel, ParseError};

use super::macros::{CustomMacro, MAX_OPT_BYTES};
use super::vocab::{
    GREEDY_IGNORED, HEADINGS, MATH_ENVS, TAB_STOPS, VERBATIM_ENVS, accent_named, citation_kind,
    is_table_rule, is_text_wrapper, layout_env_spec, symbol,
};
use super::{CANCEL_STRIDE, MAX_ENV_NAME, MAX_NESTING};

#[cfg(test)]
static EMPTY_CUSTOM_MACROS: OnceLock<HashMap<String, CustomMacro>> = OnceLock::new();

#[cfg(test)]
fn empty_custom_macros() -> &'static HashMap<String, CustomMacro> {
    EMPTY_CUSTOM_MACROS.get_or_init(HashMap::new)
}

/// One parsed LaTeX node.
#[derive(Debug, Clone)]
pub(super) enum Node {
    /// A character run, comments stripped.
    Text(String),
    /// A `{...}` group.
    Group(Vec<Node>),
    /// A control sequence with parsed or raw-captured arguments.
    Macro {
        name: String,
        opt: Option<String>,
        opt2: Option<String>,
        args: Vec<Vec<Node>>,
        raw_args: Vec<String>,
    },
    /// A `\begin{name}[opt]{arg}...\end{name}` environment. `raw` carries
    /// the body verbatim for math, verbatim, and tikz; `body` carries the
    /// parsed nodes for all other environments.
    Environment {
        name: String,
        opt: Option<String>,
        arg: Option<String>,
        raw: String,
        body: Vec<Node>,
    },
    /// `$..$`, `$$..$$`, `\[..\]` or `\(..\)`, body verbatim.
    Math { display: bool, text: String },
}

/// How many arguments a macro consumes at parse time.
pub(super) enum Sig {
    /// No arguments; adjacent groups are ordinary content.
    None,
    /// An optional `[..]` then `n` brace groups.
    Fixed(usize),
    /// As [`Sig::Fixed`], for macros whose arguments are layout: a line end
    /// or a comment before an argument does not end the call, because the
    /// argument would then read as text.
    Layout(usize),
    /// Up to two optional `[..]` note arguments then 1 brace group (`\cite`).
    Citation,
    /// Only an optional `[..]` (`\item`, `\toprule`, etc.).
    OptOnly,
    /// Table rule with optional `[..]`, optional `(trim)` (`\cmidrule`), and `n` brace args.
    Rule(usize),
    /// `\rowcolor[model]{color}[left][right]`: the overhangs are optional
    /// and must not be taken from a following `\cellcolor`.
    RowColor,
    /// Every adjacent `[..]` and `{..}`, discarded with the macro.
    Greedy,
}

/// The signature of a macro name.
pub(super) fn signature(name: &str) -> Sig {
    if GREEDY_IGNORED.contains(&name) {
        return Sig::Greedy;
    }
    if citation_kind(name).is_some() {
        return Sig::Citation;
    }
    match name {
        "hline" => return Sig::None,
        "toprule" | "midrule" | "bottomrule" | "item" => return Sig::OptOnly,
        "cline" | "cmidrule" => return Sig::Rule(1),
        "specialrule" => return Sig::Rule(3),
        "href" | "textcolor" | "colorbox" => return Sig::Fixed(2),
        "multicolumn" | "multirow" => return Sig::Fixed(3),
        "cellcolor" | "arrayrulecolor" | "doublerulesepcolor" => return Sig::Layout(1),
        "setcounter" => return Sig::Layout(2),
        "rowcolors" => return Sig::Layout(3),
        "rowcolor" => return Sig::RowColor,
        _ => {}
    }
    let fixed_one = HEADINGS.iter().any(|(heading, _)| *heading == name)
        || is_text_wrapper(name)
        || matches!(
            name,
            "title"
                | "author"
                | "date"
                | "url"
                | "caption"
                | "footnote"
                | "marginpar"
                | "thanks"
                | "altaffiliation"
                | "label"
                | "includegraphics"
                | "input"
                | "include"
                | "bibitem"
        );
    if fixed_one { Sig::Fixed(1) } else { Sig::None }
}

/// A recursive-descent reader over the source bytes.
pub(super) struct Parser<'t> {
    text: &'t str,
    pub(super) at: usize,
    depth: usize,
    tabbing: usize,
    pub(super) flattened: u64,
    no_brace_from: usize,
    no_bracket_from: usize,
    next_close_bracket: usize,
    custom_macros: &'t HashMap<String, CustomMacro>,
    cancel: Cancel,
    ticks: u32,
    pub(super) cancelled: Option<ParseError>,
}

impl<'t> Parser<'t> {
    #[cfg(test)]
    pub(super) fn new(text: &'t str) -> Self {
        Self::with_custom(text, Cancel::default(), empty_custom_macros())
    }

    pub(super) fn with_custom(
        text: &'t str,
        cancel: Cancel,
        custom_macros: &'t HashMap<String, CustomMacro>,
    ) -> Self {
        Self {
            text,
            at: 0,
            depth: 0,
            tabbing: 0,
            flattened: 0,
            no_brace_from: usize::MAX,
            no_bracket_from: usize::MAX,
            next_close_bracket: 0,
            custom_macros,
            cancel,
            ticks: 0,
            cancelled: None,
        }
    }

    fn tick(&mut self) {
        self.ticks += 1;
        if self.ticks < CANCEL_STRIDE {
            return;
        }
        self.ticks = 0;
        if let Err(error) = self.cancel.check() {
            self.cancelled = Some(error);
            self.at = self.text.len();
        }
    }

    /// Parse nodes until end of input, a closing `}`, or `\end{terminator}`.
    pub(super) fn nodes(&mut self, terminator: Option<&str>) -> Vec<Node> {
        let mut nodes = Vec::new();
        let mut run = String::new();
        while self.at < self.text.len() {
            self.tick();
            if self.at >= self.text.len() {
                break;
            }
            let rest = &self.text[self.at..];
            let c = rest.chars().next().expect("at is on a char boundary");
            match c {
                '%' => {
                    let line_end = rest.find('\n').map_or(self.text.len(), |n| self.at + n);
                    self.at = line_end;
                }
                '{' => {
                    flush_run(&mut run, &mut nodes);
                    self.at += 1;
                    nodes.push(Node::Group(self.group()));
                }
                '}' => {
                    if terminator.is_some() {
                        break;
                    }
                    self.at += 1;
                }
                '$' => {
                    flush_run(&mut run, &mut nodes);
                    nodes.push(self.math());
                }
                '\\' => {
                    if let Some(name) = self.peek_end_name()
                        && Some(name.as_str()) == terminator
                    {
                        break;
                    }
                    flush_run(&mut run, &mut nodes);
                    if let Some(node) = self.control() {
                        nodes.push(node);
                    }
                }
                '~' => {
                    run.push(' ');
                    self.at += 1;
                }
                _ => {
                    run.push(c);
                    self.at += c.len_utf8();
                }
            }
        }
        flush_run(&mut run, &mut nodes);
        nodes
    }

    /// A `{...}` group whose opening brace is already consumed.
    fn group(&mut self) -> Vec<Node> {
        if self.depth >= MAX_NESTING {
            return self.flat_group();
        }
        self.depth += 1;
        let inner = self.nodes(Some(""));
        self.depth -= 1;
        if self.text[self.at..].starts_with('}') {
            self.at += 1;
        }
        inner
    }

    /// A group past [`MAX_NESTING`], read flat without recursing.
    fn flat_group(&mut self) -> Vec<Node> {
        self.flattened += 1;
        let mut depth = 1usize;
        let mut text = String::new();
        let mut chars = self.text[self.at..].char_indices();
        let mut end = self.text.len();
        while let Some((offset, c)) = chars.next() {
            match c {
                '\\' => {
                    text.push(c);
                    if let Some((_, escaped)) = chars.next() {
                        text.push(escaped);
                    }
                }
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = self.at + offset + 1;
                        break;
                    }
                }
                _ => text.push(c),
            }
        }
        self.at = end;
        if text.is_empty() {
            Vec::new()
        } else {
            vec![Node::Text(text)]
        }
    }

    /// `$..$` or `$$..$$`, verbatim.
    fn math(&mut self) -> Node {
        let display = self.text[self.at..].starts_with("$$");
        let delim = if display { "$$" } else { "$" };
        self.at += delim.len();
        let start = self.at;
        let end = self.text[self.at..]
            .find(delim)
            .map_or(self.text.len(), |n| self.at + n);
        let body = self.text[start..end].to_owned();
        self.at = (end + delim.len()).min(self.text.len());
        Node::Math {
            display,
            text: body,
        }
    }

    /// The name of a `\end{...}` at the cursor, without consuming it.
    fn peek_end_name(&self) -> Option<String> {
        let rest = self.text[self.at..].strip_prefix("\\end")?;
        let rest = rest.trim_start();
        let inner = rest.strip_prefix('{')?;
        let window = inner
            .char_indices()
            .nth(MAX_ENV_NAME)
            .map_or(inner.len(), |(offset, _)| offset);
        let close = inner[..window].find('}')?;
        Some(inner[..close].trim().to_owned())
    }

    /// A control sequence at the cursor.
    fn control(&mut self) -> Option<Node> {
        self.at += 1;
        let rest = &self.text[self.at..];
        let first = rest.chars().next()?;
        if !first.is_ascii_alphabetic() {
            self.at += first.len_utf8();
            return match first {
                '[' => Some(self.bracket_math("\\]", true)),
                '(' => Some(self.bracket_math("\\)", false)),
                _ if self.tabbing > 0 && TAB_STOPS.contains(&first) => {
                    Some(Node::Text(" ".to_owned()))
                }
                _ => {
                    let name = first.to_string();
                    let args = if accent_named(&name).is_some() {
                        self.accent_base()
                    } else {
                        Vec::new()
                    };
                    Some(simple_macro(name, args))
                }
            };
        }

        let letters = rest.chars().take_while(char::is_ascii_alphabetic).count();
        let mut name_end = self.at + letters;
        if self.text[name_end..].starts_with('*') {
            name_end += 1;
        }
        let name = self.text[self.at..name_end].to_owned();
        self.at = name_end;

        match name.as_str() {
            "begin" => return self.environment(),
            "end" => {
                self.skip_ws();
                if self.text[self.at..].starts_with('{') {
                    self.at += 1;
                    let _ = self.take_until('}');
                }
                return None;
            }
            "def" => {
                self.consume_def_declaration();
                return None;
            }
            _ => {}
        }

        let base = name.trim_end_matches('*');
        if let Some(spec) = self
            .custom_macros
            .get(base)
            .filter(|spec| !spec.reads_as_built_in(base))
            .cloned()
        {
            let raw_args = self.take_custom_args(spec.num_args, spec.opt_default.as_deref());
            return Some(Node::Macro {
                name: base.to_owned(),
                opt: None,
                opt2: None,
                args: Vec::new(),
                raw_args,
            });
        }
        if base == "ensuremath" {
            let raw = self.take_braced_raw().unwrap_or_default();
            return Some(Node::Macro {
                name: "ensuremath".to_owned(),
                opt: None,
                opt2: None,
                args: Vec::new(),
                raw_args: vec![raw],
            });
        }
        if accent_named(base).is_some() {
            let saved = self.at;
            self.skip_blanks();
            let args = self.accent_base();
            if args.is_empty() {
                self.at = saved;
            }
            return Some(simple_macro(base.to_owned(), args));
        }
        if symbol(base).is_some() {
            self.skip_blanks();
        }
        Some(self.parse_builtin_macro(base))
    }

    fn parse_builtin_macro(&mut self, base: &str) -> Node {
        let (opt, opt2, args) = match signature(base) {
            Sig::None => (None, None, Vec::new()),
            Sig::OptOnly => (self.take_opt(), None, Vec::new()),
            Sig::Fixed(count) => {
                let opt = self.take_opt();
                let args = self.take_braced_nodes(count);
                (opt, None, args)
            }
            Sig::Layout(count) => {
                let opt = self.take_layout_opt();
                let args = self.take_layout_nodes(count);
                (opt, None, args)
            }
            Sig::Citation => {
                let opt = self.take_opt();
                let opt2 = if opt.is_some() { self.take_opt() } else { None };
                let args = self.take_braced_nodes(1);
                (opt, opt2, args)
            }
            Sig::Rule(count) => {
                let _ = self.take_opt();
                if base == "cmidrule" {
                    let _ = self.take_paren_trim();
                }
                for _ in 0..count {
                    if self.take_braced_raw().is_none() {
                        break;
                    }
                }
                let _ = is_table_rule(base);
                (None, None, Vec::new())
            }
            Sig::RowColor => {
                let opt = self.take_layout_opt();
                let args = self.take_layout_nodes(1);
                let _ = self.take_opt();
                let _ = self.take_opt();
                (opt, None, args)
            }
            Sig::Greedy => {
                self.consume_greedy_args();
                (None, None, Vec::new())
            }
        };
        Node::Macro {
            name: base.to_owned(),
            opt,
            opt2,
            args,
            raw_args: Vec::new(),
        }
    }

    fn take_braced_nodes(&mut self, count: usize) -> Vec<Vec<Node>> {
        self.take_groups(count, Self::skip_ws)
    }

    /// Brace groups that may each follow comments and one line end.
    fn take_layout_nodes(&mut self, count: usize) -> Vec<Vec<Node>> {
        self.take_groups(count, Self::skip_layout_gap)
    }

    /// An optional `[..]` that may follow comments and one line end.
    fn take_layout_opt(&mut self) -> Option<String> {
        let saved = self.at;
        self.skip_layout_gap();
        let opt = self.take_opt();
        if opt.is_none() {
            self.at = saved;
        }
        opt
    }

    fn take_groups(&mut self, count: usize, skip_gap: fn(&mut Self)) -> Vec<Vec<Node>> {
        let mut args = Vec::new();
        for _ in 0..count {
            let saved = self.at;
            skip_gap(self);
            if self.text[self.at..].starts_with('{') {
                self.at += 1;
                args.push(self.group());
            } else {
                self.at = saved;
                break;
            }
        }
        args
    }

    fn consume_greedy_args(&mut self) {
        loop {
            let saved = self.at;
            self.skip_inline_arg_gap();
            if self.text[self.at..].starts_with('[') {
                if self.take_opt().is_none() {
                    self.at = saved;
                    break;
                }
            } else if self.text[self.at..].starts_with('{') {
                if self.take_braced_raw().is_none() {
                    self.at = saved;
                    break;
                }
            } else {
                self.at = saved;
                break;
            }
        }
    }

    fn consume_def_declaration(&mut self) {
        let saved = self.at;
        self.skip_inline_arg_gap();
        if !self.text[self.at..].starts_with('\\') {
            self.at = saved;
            return;
        }
        let mut scanned = 0usize;
        while self.at < self.text.len() && scanned < MAX_ENV_NAME {
            let rest = &self.text[self.at..];
            if rest.starts_with('{') {
                let _ = self.take_braced_raw();
                return;
            }
            if rest.starts_with("\n\n") || rest.starts_with("\r\n\r\n") {
                return;
            }
            let ch = rest.chars().next().expect("non-empty");
            self.at += ch.len_utf8();
            scanned += ch.len_utf8();
        }
    }

    fn take_custom_args(&mut self, num_args: u8, opt_default: Option<&str>) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(default_val) = opt_default {
            args.push(self.take_opt().unwrap_or_else(|| default_val.to_owned()));
        }
        let needed = usize::from(num_args).saturating_sub(args.len());
        for _ in 0..needed {
            let saved = self.at;
            self.skip_inline_arg_gap();
            let rest = &self.text[self.at..];
            if rest.starts_with('{') {
                if let Some(raw) = self.take_braced_raw() {
                    args.push(raw);
                    continue;
                }
                self.at = saved;
                break;
            }
            if rest.starts_with('\\') {
                args.push(self.take_single_cs_token());
                continue;
            }
            if let Some(ch) = rest
                .chars()
                .next()
                .filter(|c| !c.is_whitespace() && *c != '}')
            {
                self.at += ch.len_utf8();
                args.push(ch.to_string());
                continue;
            }
            self.at = saved;
            break;
        }
        while args.len() < usize::from(num_args) {
            args.push(String::new());
        }
        args
    }

    fn take_single_cs_token(&mut self) -> String {
        let start = self.at;
        self.at += 1;
        let rest = &self.text[self.at..];
        let Some(first) = rest.chars().next() else {
            return "\\".to_owned();
        };
        if first.is_ascii_alphabetic() {
            let letters = rest.chars().take_while(char::is_ascii_alphabetic).count();
            self.at += letters;
        } else {
            self.at += first.len_utf8();
        }
        self.text[start..self.at].to_owned()
    }

    /// `\[..\]` or `\(..\)`, opener already consumed.
    fn bracket_math(&mut self, closer: &str, display: bool) -> Node {
        let start = self.at;
        let end = self.text[self.at..]
            .find(closer)
            .map_or(self.text.len(), |n| self.at + n);
        let body = self.text[start..end].to_owned();
        self.at = (end + closer.len()).min(self.text.len());
        Node::Math {
            display,
            text: body,
        }
    }

    /// `\begin{name}[opt]...\end{name}`, `\begin` already consumed.
    fn environment(&mut self) -> Option<Node> {
        self.skip_ws();
        if !self.text[self.at..].starts_with('{') {
            return None;
        }
        self.at += 1;
        let name = self.take_until('}')?;
        let name = name.trim().to_owned();
        let base = name.trim_end_matches('*');

        let (opt, arg) =
            if let Some(spec) = layout_env_spec(&name).or_else(|| layout_env_spec(base)) {
                self.consume_layout_args(spec);
                (None, None)
            } else if base == "minted" {
                let opt = self.take_opt();
                let arg = self.take_braced_raw();
                (opt, arg)
            } else if name == "tabular*" {
                // `\begin{tabular*}{width}[pos]{cols}`: the width is not
                // the column specification, and `[pos]` sits after it.
                let arg = self.take_braced_raw();
                let opt = self.take_opt();
                (opt, arg)
            } else {
                (self.take_opt(), None)
            };

        if self.depth >= MAX_NESTING {
            self.flattened += 1;
            return None;
        }
        if VERBATIM_ENVS.contains(&base) || MATH_ENVS.contains(&base) || base == "tikzpicture" {
            let marker = format!("\\end{{{name}}}");
            let start = self.at;
            let end = self.text[self.at..]
                .find(&marker)
                .map_or(self.text.len(), |n| self.at + n);
            let raw = self.text[start..end].to_owned();
            self.at = (end + marker.len()).min(self.text.len());
            return Some(Node::Environment {
                name,
                opt,
                arg,
                raw,
                body: Vec::new(),
            });
        }

        self.depth += 1;
        let tabbing = usize::from(base == "tabbing");
        self.tabbing += tabbing;
        let body = self.nodes(Some(&name));
        self.tabbing -= tabbing;
        self.depth -= 1;
        if self.text[self.at..].starts_with("\\end") {
            self.at += 4;
            self.skip_ws();
            if self.text[self.at..].starts_with('{') {
                self.at += 1;
                let _ = self.take_until('}');
            }
        }
        Some(Node::Environment {
            name,
            opt,
            arg,
            raw: String::new(),
            body,
        })
    }

    fn consume_layout_args(&mut self, spec: &str) {
        for ch in spec.chars() {
            match ch {
                '[' => {
                    let _ = self.take_opt();
                }
                '{' => {
                    let _ = self.take_braced_raw();
                }
                _ => {}
            }
        }
    }

    /// Brace-aware optional `[...]` argument bounded to [`MAX_OPT_BYTES`].
    fn take_opt(&mut self) -> Option<String> {
        let saved = self.at;
        self.skip_inline_arg_gap();
        if !self.text[self.at..].starts_with('[') || self.at >= self.no_bracket_from {
            self.at = saved;
            return None;
        }
        let content_start = self.at + 1;
        if self.next_close_bracket < content_start {
            match self.text[content_start..].find(']') {
                Some(offset) => self.next_close_bracket = content_start + offset,
                None => {
                    self.no_bracket_from = content_start;
                    self.at = saved;
                    return None;
                }
            }
        }
        if self.next_close_bracket - content_start >= MAX_OPT_BYTES {
            self.at = saved;
            return None;
        }
        let mut bracket_depth = 1usize;
        let mut brace_depth = 0usize;
        let mut backslashes = 0usize;
        let mut chars = self.text[content_start..].char_indices().peekable();
        while let Some((index, c)) = chars.next() {
            if index >= MAX_OPT_BYTES {
                self.at = saved;
                return None;
            }
            match c {
                '\\' => {
                    backslashes += 1;
                    continue;
                }
                '%' if backslashes.is_multiple_of(2) => {
                    backslashes = 0;
                    while let Some(&(_, next)) = chars.peek() {
                        if next == '\n' {
                            break;
                        }
                        chars.next();
                    }
                    continue;
                }
                '\n' if brace_depth == 0 => {
                    let after_nl = self.text[content_start + index + 1..]
                        .trim_start_matches([' ', '\t', '\r']);
                    if after_nl.starts_with('\n') {
                        self.at = saved;
                        return None;
                    }
                }
                '{' if backslashes.is_multiple_of(2) => brace_depth += 1,
                '}' if backslashes.is_multiple_of(2) => brace_depth = brace_depth.saturating_sub(1),
                '[' if backslashes.is_multiple_of(2) && brace_depth == 0 => bracket_depth += 1,
                ']' if backslashes.is_multiple_of(2) && brace_depth == 0 => {
                    bracket_depth -= 1;
                    if bracket_depth == 0 {
                        let inner = self.text[content_start..content_start + index].to_owned();
                        self.at = content_start + index + 1;
                        return Some(inner);
                    }
                }
                _ => {}
            }
            backslashes = 0;
        }
        self.at = saved;
        None
    }

    /// Optional `(lr)` trim specifier used by booktabs `\cmidrule`.
    fn take_paren_trim(&mut self) -> Option<String> {
        let saved = self.at;
        self.skip_ws();
        let rest = self.text[self.at..].strip_prefix('(')?;
        let mut limit = rest.len().min(64);
        while !rest.is_char_boundary(limit) {
            limit -= 1;
        }
        let Some(close) = rest[..limit].find(')') else {
            self.at = saved;
            return None;
        };
        if rest[..close].contains('\n') {
            self.at = saved;
            return None;
        }
        let inner = rest[..close].to_owned();
        let rest_start = self.text.len() - rest.len();
        self.at = rest_start + close + 1;
        Some(inner)
    }

    /// Raw balanced `{...}` group, skipping inline spaces and comments before `{`.
    fn take_braced_raw(&mut self) -> Option<String> {
        let saved = self.at;
        self.skip_inline_arg_gap();
        if !self.text[self.at..].starts_with('{') || self.at >= self.no_brace_from {
            self.at = saved;
            return None;
        }
        let inner_start = self.at + 1;
        let mut depth = 1usize;
        let mut backslashes = 0usize;
        let mut chars = self.text[inner_start..].char_indices().peekable();
        while let Some((index, c)) = chars.next() {
            match c {
                '\\' => {
                    backslashes += 1;
                    continue;
                }
                '%' if backslashes.is_multiple_of(2) => {
                    backslashes = 0;
                    while let Some(&(_, next)) = chars.peek() {
                        if next == '\n' {
                            break;
                        }
                        chars.next();
                    }
                    continue;
                }
                '{' if backslashes.is_multiple_of(2) => depth += 1,
                '}' if backslashes.is_multiple_of(2) => {
                    depth -= 1;
                    if depth == 0 {
                        let inner = self.text[inner_start..inner_start + index].to_owned();
                        self.at = inner_start + index + 1;
                        return Some(inner);
                    }
                }
                _ => {}
            }
            backslashes = 0;
        }
        self.no_brace_from = saved;
        self.at = saved;
        None
    }

    /// Text up to (and consuming) `close`; `None` at EOF.
    fn take_until(&mut self, close: char) -> Option<String> {
        let absent_from = match close {
            '}' => &mut self.no_brace_from,
            ']' => &mut self.no_bracket_from,
            _ => return self.scan_until(close),
        };
        if self.at >= *absent_from {
            return None;
        }
        let Some(end) = self.text[self.at..].find(close) else {
            *absent_from = self.at;
            return None;
        };
        let inner = self.text[self.at..self.at + end].to_owned();
        self.at += end + close.len_utf8();
        Some(inner)
    }

    fn scan_until(&mut self, close: char) -> Option<String> {
        let end = self.text[self.at..].find(close)?;
        let inner = self.text[self.at..self.at + end].to_owned();
        self.at += end + close.len_utf8();
        Some(inner)
    }

    fn skip_ws(&mut self) {
        while self.text[self.at..].starts_with([' ', '\t']) {
            self.at += 1;
        }
    }

    /// Skip spaces, tabs, `%...\n` comments, and at most one line break.
    fn skip_inline_arg_gap(&mut self) {
        let mut saw_newline = false;
        loop {
            self.skip_ws();
            let rest = &self.text[self.at..];
            if rest.starts_with('%') {
                let end = rest.find('\n').map_or(self.text.len(), |n| self.at + n);
                self.at = end;
                continue;
            }
            if !saw_newline
                && let Some(after) = rest
                    .strip_prefix("\r\n")
                    .or_else(|| rest.strip_prefix('\n'))
            {
                let next = after.trim_start_matches([' ', '\t']);
                if !next.starts_with(['\n', '\r']) {
                    saw_newline = true;
                    self.at = self.text.len() - next.len();
                    continue;
                }
            }
            break;
        }
    }

    /// [`Self::skip_inline_arg_gap`] over any number of comment lines: TeX
    /// drops a comment together with its line end, so only a blank line
    /// ends the call.
    fn skip_layout_gap(&mut self) {
        loop {
            self.skip_inline_arg_gap();
            let rest = &self.text[self.at..];
            let Some(line) = rest
                .strip_prefix("\r\n")
                .or_else(|| rest.strip_prefix('\n'))
            else {
                return;
            };
            // The inner gap stops at a line end when a blank line follows
            // or when it already took one, which only comments can precede.
            let next = line.trim_start_matches([' ', '\t']);
            if next.is_empty() || next.starts_with(['\n', '\r']) {
                return;
            }
            self.at = self.text.len() - next.len();
        }
    }

    /// Skip blanks and at most one line end after a control word.
    fn skip_blanks(&mut self) {
        self.skip_ws();
        let rest = &self.text[self.at..];
        let Some(line) = rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))
        else {
            return;
        };
        let next = line.trim_start_matches([' ', '\t']);
        if next.is_empty() || next.starts_with(['\n', '\r']) {
            return;
        }
        self.at = self.text.len() - next.len();
    }

    fn accent_base(&mut self) -> Vec<Vec<Node>> {
        let rest = &self.text[self.at..];
        let mut chars = rest.chars();
        match chars.next() {
            Some('{') => {
                self.at += 1;
                vec![self.group()]
            }
            Some('\\') => {
                let name = chars.as_str();
                let letters = name.chars().take_while(char::is_ascii_alphabetic).count();
                let dotless = &name[..letters];
                if dotless == "i" || dotless == "j" {
                    self.at += 1 + letters;
                    self.skip_blanks();
                    vec![vec![simple_macro(dotless.to_owned(), Vec::new())]]
                } else {
                    Vec::new()
                }
            }
            Some(letter) if letter.is_alphanumeric() => {
                self.at += letter.len_utf8();
                vec![vec![Node::Text(letter.to_string())]]
            }
            _ => Vec::new(),
        }
    }
}

fn simple_macro(name: String, args: Vec<Vec<Node>>) -> Node {
    Node::Macro {
        name,
        opt: None,
        opt2: None,
        args,
        raw_args: Vec::new(),
    }
}

/// Close a pending text run into the node list.
fn flush_run(run: &mut String, nodes: &mut Vec<Node>) {
    if !run.is_empty() {
        nodes.push(Node::Text(std::mem::take(run)));
    }
}
