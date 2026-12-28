// SPDX-License-Identifier: Apache-2.0

//! Tolerant recursive-descent LaTeX parser.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
#[cfg(test)]
use std::sync::OnceLock;

use crate::parse::{Cancel, ParseError};

use super::macros::CustomMacro;
use super::shows::Shows;
use super::siunitx::quantity_args;
use super::vocab::{
    ASSIGNED, BOX_SPECS, CITATIONS, HEADINGS, IGNORED_SPECS, LITERAL_ARGS, MATH_ENVS, SUB_FLOATS,
    TAB_STOPS, TABULAR_ENVS, VERBATIM_ENVS, accent_named, front_matter_role, is_picture,
    is_text_wrapper, layout_env_spec, symbol, takes_a_name,
};
use super::{CANCEL_STRIDE, MAX_ENV_NAME, MAX_NESTING};

mod args;
mod code;
mod conditionals;

pub(super) use code::CODE_WITH_COMMANDS;
use code::Code;

/// The characters [`Parser::nodes`] does not read as plain text. All are
/// ASCII, so the text between two of them is whole characters.
const READ_APART: &[u8] = b"%{}$\\~&-`'";

#[cfg(test)]
static EMPTY_CUSTOM_MACROS: OnceLock<HashMap<String, CustomMacro>> = OnceLock::new();

#[cfg(test)]
fn empty_custom_macros() -> &'static HashMap<String, CustomMacro> {
    EMPTY_CUSTOM_MACROS.get_or_init(HashMap::new)
}

/// One parsed LaTeX node. Options are boxed because most nodes have none and
/// lists of nodes are moved as they grow, so their size is felt.
#[derive(Debug, Clone)]
pub(super) enum Node {
    /// A character run, comments stripped.
    Text(String),
    /// A character run with alignment tabs: each `&` is a cell boundary in
    /// a table and text elsewhere, since a macro or an environment this
    /// reader does not know may hold an address or code. One node for the
    /// run keeps large tables small.
    Cells(String),
    /// A `{...}` group.
    Group(Vec<Node>),
    /// A control sequence with parsed or raw-captured arguments.
    Macro {
        name: String,
        opt: Option<Box<str>>,
        opt2: Option<Box<str>>,
        args: Vec<Vec<Node>>,
        raw_args: Vec<String>,
        /// What the call and its arguments hold.
        shows: Shows,
    },
    /// A `\begin{name}[opt]{arg}...\end{name}` environment. `raw` carries
    /// the body verbatim for math, verbatim, and tikz; `body` carries the
    /// parsed nodes for all other environments.
    Environment {
        name: String,
        opt: Option<Box<str>>,
        arg: Option<Box<str>>,
        raw: String,
        body: Vec<Node>,
        /// What the environment and its body hold.
        shows: Shows,
    },
    /// `$..$`, `$$..$$`, `\[..\]` or `\(..\)`, body verbatim.
    Math { display: bool, text: String },
}

/// How many arguments a macro consumes at parse time.
#[derive(Clone, Copy)]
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
    /// `\multirow[pos]{rows}[struts]{width}[shift]{text}`, where the width
    /// may also be a bare `*` or `=`.
    MultiRow,
    /// Arguments that are discarded with the macro.
    Ignored(&'static str),
    /// A box: every argument but the last is layout.
    Boxed(&'static str),
    /// A TeX parameter or primitive with an unbraced value.
    Assigned,
    /// A siunitx quantity: an optional `[..]` only when a brace group
    /// follows, then up to `n` brace groups. With no brace group the call
    /// takes nothing, so `\SI [12]` keeps its brackets.
    Siunitx(usize),
}

/// The macros the long lists of the vocabulary name, by name: every macro of
/// a document asks for its signature, and most are on none of the lists.
static LISTED: LazyLock<HashMap<&str, Sig>> = LazyLock::new(|| {
    let citations = CITATIONS.iter().map(|(name, _)| (*name, Sig::Citation));
    let assigned = ASSIGNED.iter().map(|name| (*name, Sig::Assigned));
    let boxes = BOX_SPECS
        .iter()
        .map(|(name, spec)| (*name, Sig::Boxed(spec)));
    let ignored = IGNORED_SPECS
        .iter()
        .map(|(name, spec)| (*name, Sig::Ignored(spec)));
    citations
        .chain(assigned)
        .chain(boxes)
        .chain(ignored)
        .collect()
});

/// The signature of a macro name.
pub(super) fn signature(name: &str) -> Sig {
    if let Some(listed) = LISTED.get(name) {
        return *listed;
    }
    if let Some(count) = quantity_args(name) {
        return Sig::Siunitx(count);
    }
    match name {
        "hline" => return Sig::None,
        "toprule" | "midrule" | "bottomrule" | "item" | "tabularnewline" | "footnotemark"
        | "addlinespace" => {
            return Sig::OptOnly;
        }
        "cline" | "cmidrule" => return Sig::Rule(1),
        "specialrule" => return Sig::Rule(3),
        "href" | "textcolor" | "colorbox" | "captionof" | "texorpdfstring" | "subcaptionbox"
        | "mintinline" => {
            return Sig::Fixed(2);
        }
        "multicolumn" => return Sig::Fixed(3),
        "multirow" => return Sig::MultiRow,
        "cellcolor" | "arrayrulecolor" | "doublerulesepcolor" => return Sig::Layout(1),
        "setcounter" => return Sig::Layout(2),
        "rowcolors" => return Sig::Layout(3),
        "rowcolor" => return Sig::RowColor,
        _ => {}
    }
    let fixed_one = HEADINGS.iter().any(|(heading, _)| *heading == name)
        || is_text_wrapper(name)
        || front_matter_role(name).is_some()
        || SUB_FLOATS.contains(&name)
        || is_picture(name)
        || LITERAL_ARGS.contains(&name)
        || matches!(
            name,
            "title"
                | "author"
                | "date"
                | "url"
                | "caption"
                | "footnote"
                | "footnotetext"
                | "marginpar"
                | "thanks"
                | "altaffiliation"
                | "label"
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
    /// Set while the argument of a macro is a name or typewriter text, in
    /// which `--`, quotes and `&` are the characters themselves.
    pub(super) literal: bool,
    /// Set in a table: `&` ends a cell even where signs are as written.
    cells: bool,
    /// The conditionals `\newif` declares, collected when first asked for.
    declared_ifs: Option<HashSet<&'t str>>,
    /// The code environments the document has declared so far.
    declared_code: HashMap<String, Code>,
    /// The sign that starts and ends code after a `\MakeShortVerb`.
    short_verb: Option<u8>,
    /// Scans for the end of an `\iffalse` that found none.
    failed_scans: u8,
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
            literal: false,
            cells: false,
            declared_ifs: None,
            declared_code: HashMap::new(),
            short_verb: None,
            failed_scans: 0,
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
        let mut tabs = false;
        while self.at < self.text.len() {
            self.tick();
            if self.at >= self.text.len() {
                break;
            }
            let rest = &self.text[self.at..];
            let c = rest.chars().next().expect("at is on a char boundary");
            if self.short_verb.is_some_and(|sign| char::from(sign) == c) {
                if let Some(code) = self.short_code() {
                    flush_run(&mut run, &mut tabs, &mut nodes);
                    nodes.push(code);
                } else {
                    run.push(c);
                    self.at += 1;
                }
                continue;
            }
            match c {
                '%' => {
                    let line_end = rest.find('\n').map_or(self.text.len(), |n| self.at + n);
                    self.at = line_end;
                }
                '{' => {
                    flush_run(&mut run, &mut tabs, &mut nodes);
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
                    flush_run(&mut run, &mut tabs, &mut nodes);
                    nodes.push(self.math());
                }
                '\\' => {
                    if let Some(name) = self.peek_end_name()
                        && Some(name.as_str()) == terminator
                    {
                        break;
                    }
                    flush_run(&mut run, &mut tabs, &mut nodes);
                    if let Some(node) = self.control() {
                        nodes.push(node);
                    }
                }
                '~' => {
                    run.push(' ');
                    self.at += 1;
                }
                '&' if !self.literal || self.cells => {
                    // Nothing else puts one in a run of a table.
                    run.push('&');
                    tabs = true;
                    self.at += 1;
                }
                '-' | '`' | '\'' if !self.literal => {
                    let (printed, len) = ligature(rest);
                    run.push(printed);
                    self.at += len;
                }
                _ => {
                    let first = c.len_utf8();
                    let sign = self.short_verb.unwrap_or(b'%');
                    let plain = rest.as_bytes()[first..]
                        .iter()
                        .take_while(|byte| !READ_APART.contains(byte) && **byte != sign)
                        .count();
                    run.push_str(&rest[..first + plain]);
                    self.at += first + plain;
                }
            }
        }
        flush_run(&mut run, &mut tabs, &mut nodes);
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
                '\\' => {
                    self.skip_row_space();
                    Some(simple_macro("\\".to_owned(), Vec::new()))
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
            "def" | "edef" | "gdef" | "xdef" => {
                self.consume_def_declaration();
                return None;
            }
            "iffalse" => {
                self.skip_false_branch();
                return None;
            }
            "ExplSyntaxOn" => {
                // Programming, not text, up to the end of the document when
                // it is never switched off.
                let rest = &self.text[self.at..];
                const OFF: &str = "\\ExplSyntaxOff";
                self.at = rest
                    .find(OFF)
                    .map_or(self.text.len(), |n| self.at + n + OFF.len());
                return None;
            }
            "verb" | "verb*" | "lstinline" => {
                if let Some(code) = self.take_verb(&name) {
                    return Some(code::verb(code));
                }
            }
            _ if self.custom_macros.contains_key(name.trim_end_matches('*')) => {}
            "Verb" | "Verb*" => {
                if let Some(code) = self.take_verb(&name) {
                    return Some(code::verb(code));
                }
            }
            "url" | "path" | "nolinkurl" | "mintinline" => {
                if let Some(node) = self.delimited_argument(&name) {
                    return Some(node);
                }
            }
            "lstnewenvironment"
            | "DefineVerbatimEnvironment"
            | "newtcblisting"
            | "NewTCBListing"
            | "DeclareTCBListing"
            | "newminted" => self.declare_code(&name),
            "MakeShortVerb" | "MakeShortVerb*" | "DefineShortVerb" | "DeleteShortVerb"
            | "UndefineShortVerb" => {
                self.short_verb(name.trim_end_matches('*'));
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
                shows: Shows::CUSTOM,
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
                shows: Shows::default(),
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
        let mut node = self.parse_builtin_macro(base);
        if matches!(name.as_str(), "caption*" | "captionof*")
            && let Node::Macro { shows, .. } = &mut node
        {
            *shows = shows.with(Shows::STARRED);
        }
        Some(node)
    }

    fn parse_builtin_macro(&mut self, base: &str) -> Node {
        let outer = (self.literal, self.cells);
        if takes_a_name(base) || base == "texttt" || LITERAL_ARGS.contains(&base) {
            (self.literal, self.cells) = (true, false);
        }
        let node = self.read_builtin_macro(base);
        (self.literal, self.cells) = outer;
        node
    }

    fn read_builtin_macro(&mut self, base: &str) -> Node {
        let (opt, opt2, args) = match signature(base) {
            Sig::None => (None, None, Vec::new()),
            Sig::Fixed(count) if matches!(base, "url" | "href") => {
                let opt = self.take_opt();
                let mut args: Vec<Vec<Node>> = Vec::new();
                if let Some(url) = self.take_url() {
                    args.push(if url.contains('\\') {
                        // An address built from the document's own macros.
                        let mut inner =
                            Parser::with_custom(&url, Cancel::default(), self.custom_macros);
                        inner.literal = true;
                        inner.nodes(None)
                    } else {
                        vec![Node::Text(url)]
                    });
                }
                if !args.is_empty() {
                    args.extend(self.take_braced_nodes(count - 1));
                }
                (opt, None, args)
            }
            Sig::Fixed(count) if base == "captionof" => {
                // `{type}[list entry]{caption}`
                let mut args = self.take_braced_nodes(1);
                let opt = self.take_opt();
                args.extend(self.take_braced_nodes(count - 1));
                (opt, None, args)
            }
            Sig::Fixed(_) if base == "subcaptionbox" => {
                // `[list entry]{caption}[width][position]{content}`
                let opt = self.take_opt();
                let mut args = self.take_layout_nodes(1);
                if !args.is_empty() {
                    let saved = self.at;
                    let _ = self.take_opt().and_then(|_| self.take_opt());
                    let content = self.take_layout_nodes(1);
                    if content.is_empty() {
                        self.at = saved;
                    }
                    args.extend(content);
                }
                (opt, None, args)
            }
            Sig::Fixed(count) if SUB_FLOATS.contains(&base) => {
                // `[list entry][caption]`: with one bracket, it is both.
                let first = self.take_opt();
                let second = if first.is_some() {
                    self.take_opt()
                } else {
                    None
                };
                (second.or(first), None, self.take_layout_nodes(count))
            }
            Sig::Fixed(count) if base == "multicolumn" => {
                let opt = self.take_opt();
                let mut args = self.arguments_without_code(count - 1);
                args.extend(self.take_layout_nodes(1));
                (opt, None, args)
            }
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
                (None, None, Vec::new())
            }
            Sig::RowColor => {
                let opt = self.take_layout_opt();
                let args = self.take_layout_nodes(1);
                let _ = self.take_opt();
                let _ = self.take_opt();
                (opt, None, args)
            }
            Sig::MultiRow => {
                let _ = self.take_opt();
                let mut args = self.take_braced_nodes(1);
                let _ = self.take_opt();
                self.skip_ws();
                if self.text[self.at..].starts_with(['*', '=']) {
                    self.at += 1;
                    args.push(Vec::new());
                } else {
                    args.extend(self.take_braced_nodes(1));
                }
                let _ = self.take_opt();
                args.extend(self.take_groups(1, Self::skip_layout_gap));
                (None, None, args)
            }
            Sig::Ignored(spec) => {
                self.skip_args(spec);
                (None, None, Vec::new())
            }
            Sig::Boxed(spec) => {
                let saved = self.at;
                self.skip_args(&spec[..spec.len() - 1]);
                let args = self.take_groups(1, Self::skip_layout_gap);
                if args.is_empty() {
                    self.at = saved;
                }
                (None, None, args)
            }
            Sig::Assigned => {
                self.skip_assigned_value();
                (None, None, Vec::new())
            }
            Sig::Siunitx(count) => {
                let saved = self.at;
                let opt = self.take_opt();
                let args = self.take_braced_nodes(count);
                if args.is_empty() {
                    self.at = saved;
                    (None, None, Vec::new())
                } else {
                    (opt, None, args)
                }
            }
        };
        Node::Macro {
            name: base.to_owned(),
            opt: opt.map(String::into_boxed_str),
            opt2: opt2.map(String::into_boxed_str),
            shows: Shows::in_macro(base, &args),
            args,
            raw_args: Vec::new(),
        }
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
            } else if base == "tcblisting" {
                // `{options}`
                let _ = self.take_braced_raw();
                (None, None)
            } else if MATH_ENVS.contains(&base) || self.starts_with_code(base) {
                // A bracket that opens a formula or code is part of it.
                (None, None)
            } else if matches!(name.as_str(), "tabular*" | "supertabular*")
                || matches!(base, "tabularx" | "tabulary" | "xltabular")
            {
                // `\begin{tabular*}{width}[pos]{cols}`: the width is not
                // the column specification, and `[pos]` sits after it.
                let _ = (base == "xltabular").then(|| self.take_opt());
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
        let code = self.code_environment(base, opt.as_deref());
        if matches!(code, Some(Code::Raw(_))) || MATH_ENVS.contains(&base) || base == "tikzpicture"
        {
            let marker = format!("\\end{{{name}}}");
            let start = self.at;
            let end = self.text[self.at..]
                .find(&marker)
                .map_or(self.text.len(), |n| self.at + n);
            let raw = self.text[start..end].to_owned();
            self.at = (end + marker.len()).min(self.text.len());
            let (name, arg) = match code {
                // One of the document is named like what it is made of.
                Some(Code::Raw(Some(language))) => ("minted".to_owned(), Some(language)),
                Some(Code::Raw(None)) if !VERBATIM_ENVS.contains(&base) => {
                    ("verbatim".to_owned(), arg)
                }
                _ => (name, arg),
            };
            return Some(Node::Environment {
                shows: Shows::in_environment(&name, &[]),
                name,
                opt: opt.map(String::into_boxed_str),
                arg: arg.map(String::into_boxed_str),
                raw,
                body: Vec::new(),
            });
        }

        self.depth += 1;
        let tabbing = usize::from(base == "tabbing");
        self.tabbing += tabbing;
        let outer = (self.literal, self.cells);
        let with_commands = matches!(code, Some(Code::WithCommands));
        self.literal |= with_commands;
        self.cells = !with_commands && (self.cells || TABULAR_ENVS.contains(&base));
        let preamble = TABULAR_ENVS
            .contains(&base)
            .then(|| self.preamble_without_code())
            .flatten();
        let mut body = self.nodes(Some(&name));
        if let Some(preamble) = preamble {
            body.insert(0, preamble);
        }
        (self.literal, self.cells) = outer;
        // The walk knows all of these by one name.
        let name = if with_commands {
            CODE_WITH_COMMANDS.to_owned()
        } else {
            name
        };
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
            shows: Shows::in_environment(&name, &body),
            name,
            opt: opt.map(String::into_boxed_str),
            arg: arg.map(String::into_boxed_str),
            raw: String::new(),
            body,
        })
    }
}

/// The character LaTeX prints for the dashes or quotes at the start of
/// `text`, and the bytes they take.
fn ligature(text: &str) -> (char, usize) {
    for (source, printed) in [("---", '—'), ("--", '–'), ("``", '“'), ("''", '”')] {
        if text.starts_with(source) {
            return (printed, source.len());
        }
    }
    (text.chars().next().unwrap_or(' '), 1)
}

fn simple_macro(name: String, args: Vec<Vec<Node>>) -> Node {
    Node::Macro {
        shows: Shows::in_macro(&name, &args),
        name,
        opt: None,
        opt2: None,
        args,
        raw_args: Vec::new(),
    }
}

/// Close a pending text run into the node list.
fn flush_run(run: &mut String, tabs: &mut bool, nodes: &mut Vec<Node>) {
    if !run.is_empty() {
        let text = std::mem::take(run);
        nodes.push(if std::mem::take(tabs) {
            Node::Cells(text)
        } else {
            Node::Text(text)
        });
    }
}
