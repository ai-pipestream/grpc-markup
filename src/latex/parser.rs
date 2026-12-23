// SPDX-License-Identifier: Apache-2.0

//! Tolerant recursive-descent LaTeX parser.

use std::collections::HashMap;
#[cfg(test)]
use std::sync::OnceLock;

use crate::parse::{Cancel, ParseError};

use super::macros::{CustomMacro, MAX_OPT_BYTES};
use super::vocab::{
    ASSIGNED, HEADINGS, MATH_ENVS, SUB_FLOATS, TAB_STOPS, VERBATIM_ENVS, accent_named, box_spec,
    citation_kind, front_matter_role, ignored_spec, is_picture, is_text_wrapper, layout_env_spec,
    symbol, takes_a_name,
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
    /// An alignment tab, `&`: a cell boundary inside a table.
    Tab,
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
    /// `\multirow[pos]{rows}[struts]{width}[shift]{text}`, where the width
    /// may also be a bare `*` or `=`.
    MultiRow,
    /// Arguments that are discarded with the macro.
    Ignored(&'static str),
    /// A box: every argument but the last is layout.
    Boxed(&'static str),
    /// A TeX parameter or primitive with an unbraced value.
    Assigned,
}

/// The signature of a macro name.
pub(super) fn signature(name: &str) -> Sig {
    if let Some(spec) = ignored_spec(name) {
        return Sig::Ignored(spec);
    }
    if let Some(spec) = box_spec(name) {
        return Sig::Boxed(spec);
    }
    if ASSIGNED.contains(&name) {
        return Sig::Assigned;
    }
    if citation_kind(name).is_some() {
        return Sig::Citation;
    }
    match name {
        "hline" => return Sig::None,
        "toprule" | "midrule" | "bottomrule" | "item" | "tabularnewline" | "footnotemark" => {
            return Sig::OptOnly;
        }
        "cline" | "cmidrule" => return Sig::Rule(1),
        "specialrule" => return Sig::Rule(3),
        "href" | "textcolor" | "colorbox" | "captionof" | "texorpdfstring" | "subcaptionbox" => {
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
    literal: bool,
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
                '&' if !self.literal => {
                    flush_run(&mut run, &mut nodes);
                    nodes.push(Node::Tab);
                    self.at += 1;
                }
                '-' | '`' | '\'' if !self.literal => {
                    let (printed, len) = ligature(rest);
                    run.push(printed);
                    self.at += len;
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
                    return Some(Node::Macro {
                        name: "verb".to_owned(),
                        opt: None,
                        opt2: None,
                        args: Vec::new(),
                        raw_args: vec![code],
                    });
                }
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
        let outer = self.literal;
        self.literal |= takes_a_name(base) || base == "texttt";
        let node = self.read_builtin_macro(base);
        self.literal = outer;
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
            Sig::Fixed(count) if SUB_FLOATS.contains(&base) => {
                // `[list entry][caption]`: with one bracket, it is both.
                let first = self.take_opt();
                let second = if first.is_some() {
                    self.take_opt()
                } else {
                    None
                };
                (second.or(first), None, self.take_braced_nodes(count))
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

    /// Skip the arguments of `spec`, in the notation of
    /// [`super::vocab::IGNORED_SPECS`], up to the first one that is missing.
    fn skip_args(&mut self, spec: &str) {
        for kind in spec.chars() {
            let taken = match kind {
                '[' => {
                    let _ = self.take_opt();
                    true
                }
                '=' => {
                    self.skip_blanks();
                    if self.text[self.at..].starts_with('=') {
                        self.at += 1;
                    }
                    true
                }
                'c' => self.take_braced_raw().is_some() || self.skip_control_sequence(),
                _ => self.take_braced_raw().is_some(),
            };
            if !taken {
                return;
            }
        }
    }

    /// Skip one control sequence of a definition, whose name may hold `@`.
    fn skip_control_sequence(&mut self) -> bool {
        let saved = self.at;
        self.skip_inline_arg_gap();
        let Some(rest) = self.text[self.at..].strip_prefix('\\') else {
            self.at = saved;
            return false;
        };
        let letters = rest
            .find(|c: char| !c.is_ascii_alphabetic() && c != '@')
            .unwrap_or(rest.len());
        self.at += 1 + if letters > 0 {
            letters
        } else {
            rest.chars().next().map_or(0, char::len_utf8)
        };
        true
    }

    /// Skip the unbraced value of a TeX parameter or primitive: a number or
    /// a length with its `plus` and `minus`. Braces are taken too, which is
    /// how `\vskip{1cm}` is often written.
    fn skip_assigned_value(&mut self) {
        self.skip_ws();
        let mut rest = &self.text[self.at..];
        if rest.starts_with('{') {
            let _ = self.take_braced_raw();
            return;
        }
        if let Some(value) = rest.strip_prefix('=') {
            rest = value.trim_start_matches([' ', '\t']);
        }
        let Some(mut rest) = after_quantity(rest, false) else {
            return;
        };
        for word in ["plus", "minus"] {
            if let Some(after) = rest.trim_start_matches([' ', '\t']).strip_prefix(word)
                && let Some(after) = after_quantity(after.trim_start_matches([' ', '\t']), false)
            {
                rest = after;
            }
        }
        self.at = self.text.len() - rest.len();
    }

    /// Skip the star and the extra space of a row or line end:
    /// `\\*[2pt]`. A bracket that holds no length is text.
    fn skip_row_space(&mut self) {
        if self.text[self.at..].starts_with('*') {
            self.at += 1;
        }
        let rest = self.text[self.at..].trim_start_matches([' ', '\t']);
        if let Some(inner) = rest.strip_prefix('[')
            && let Some(after) = after_quantity(inner.trim_start_matches([' ', '\t']), true)
            && let Some(after) = after.trim_start_matches([' ', '\t']).strip_prefix(']')
        {
            self.at = self.text.len() - after.len();
        }
    }

    /// Skip what `\iffalse` switches off: to its `\else` or its `\fi`,
    /// past the conditionals inside.
    fn skip_false_branch(&mut self) {
        let mut depth = 0usize;
        while let Some(hit) = self.text[self.at..].find('\\') {
            let name = &self.text[self.at + hit + 1..];
            let letters = name
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(name.len());
            self.at += hit + 1 + letters;
            match &name[..letters] {
                "" => self.at += name.chars().next().map_or(0, char::len_utf8),
                "fi" | "else" if depth == 0 => return,
                "fi" => depth -= 1,
                // `\iff` is the only other macro here that is no conditional.
                "iff" => {}
                other if other.starts_with("if") => depth += 1,
                _ => {}
            }
        }
        self.at = self.text.len();
    }

    /// The code of `\verb|..|` or `\lstinline[..]{..}`, on one line.
    fn take_verb(&mut self, name: &str) -> Option<String> {
        let saved = self.at;
        if name == "lstinline" {
            let _ = self.take_opt();
        }
        let rest = &self.text[self.at..];
        let open = rest.chars().next()?;
        let close = if open == '{' && name == "lstinline" {
            '}'
        } else {
            open
        };
        let body = &rest[open.len_utf8()..];
        let end = body
            .char_indices()
            .take(MAX_OPT_BYTES)
            .find(|(_, c)| *c == close || *c == '\n')
            .filter(|(_, c)| *c == close)
            .map(|(end, _)| end);
        let Some(end) = end.filter(|_| !open.is_whitespace()) else {
            self.at = saved;
            return None;
        };
        self.at += open.len_utf8() + end + close.len_utf8();
        Some(body[..end].to_owned())
    }

    /// The address of a `\url` or `\href`, in which `%` starts no comment
    /// and every other character stands for itself. An escaped `\%`, `\#`,
    /// `\&` or `\_` is that character.
    fn take_url(&mut self) -> Option<String> {
        let saved = self.at;
        self.skip_ws();
        let Some(rest) = self.text[self.at..]
            .strip_prefix('{')
            .filter(|_| self.at < self.no_brace_from)
        else {
            self.at = saved;
            return None;
        };
        let mut url = String::new();
        let mut depth = 0usize;
        let mut chars = rest.char_indices().peekable();
        while let Some((index, c)) = chars.next() {
            match c {
                '}' if depth == 0 => {
                    self.at += 1 + index + 1;
                    return Some(url);
                }
                '{' => depth += 1,
                '}' => depth -= 1,
                '\\' if matches!(chars.peek(), Some((_, '%' | '#' | '&' | '_' | '~'))) => continue,
                _ => {}
            }
            url.push(c);
        }
        self.no_brace_from = saved;
        self.at = saved;
        None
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
            } else if MATH_ENVS.contains(&base) {
                // A bracket that opens a formula is part of it.
                (None, None)
            } else if name == "tabular*" || matches!(base, "tabularx" | "tabulary" | "xltabular") {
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

/// What follows a number, a length or a length macro at the start of
/// `text`; `None` when it starts with neither. After a number, only a name
/// that reads as a length belongs to it (`0.5\textwidth`) unless
/// `any_name`: in `\looseness=-1\textbf{a}` the macro is text.
fn after_quantity(text: &str, any_name: bool) -> Option<&str> {
    let unsigned = text.trim_start_matches(['+', '-', ' ', '\t']);
    let number = unsigned.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    let mut rest = number;
    if let Some(name) = number.strip_prefix('\\') {
        let after = name.trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '@');
        let name = &name[..name.len() - after.len()];
        let is_length = any_name
            || number.len() == unsigned.len()
            || ["width", "height", "depth", "skip", "indent", "sep", "size"]
                .iter()
                .any(|end| name.ends_with(end));
        if !name.is_empty() && is_length {
            return Some(after);
        }
    }
    if number.len() == unsigned.len() {
        return None;
    }
    let unit = number.trim_start_matches([' ', '\t']);
    for name in [
        "true pt", "pt", "pc", "in", "bp", "cm", "mm", "dd", "cc", "sp", "em", "ex", "mu", "fil",
    ] {
        if let Some(after) = unit.strip_prefix(name) {
            // `fil`, `fill` and `filll`.
            let after = if name == "fil" {
                after.trim_start_matches('l')
            } else {
                after
            };
            if !after.starts_with(|c: char| c.is_ascii_alphabetic()) {
                rest = after;
            }
            break;
        }
    }
    Some(rest)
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
