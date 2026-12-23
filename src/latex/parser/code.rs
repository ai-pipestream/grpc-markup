// SPDX-License-Identifier: Apache-2.0

//! Code, which LaTeX prints as it is written: the environments and the
//! inline forms of the packages, and those a document declares.

use super::{Node, Parser, simple_macro};
use crate::latex::macros::{
    code_end, scan_balanced_brace, scan_balanced_bracket, skip_ws_and_comments,
    strip_latex_comments,
};
use crate::latex::shows::Shows;
use crate::latex::vocab::VERBATIM_ENVS;
use crate::latex::walk::split_top_level_commas;

/// Code environments in which commands still work, so that only the
/// characters are read as written.
const WITH_COMMANDS: &[&str] = &[
    "alltt",
    "sphinxalltt",
    "code",
    "semiverbatim",
    "Highlighting",
    "sphinxVerbatim",
    "sphinxVerbatimintable",
];

/// The name the nodes of all of these have.
pub(in crate::latex) const CODE_WITH_COMMANDS: &str = "alltt";

/// The option of a `Verbatim`, as `commandchars=\\\{\}`, that turns the
/// commands in it on.
const COMMANDS_ON: &str = "commandchars";

/// The macro that declares one as `[name]{language}`, its name otherwise the
/// language and `code`. The others are all `[..]{name}`.
const MINTED: &str = "newminted";

/// How far behind a declaration its name is looked for, so that many of
/// them with no end do not each read the rest of the document.
const MAX_DECLARATION: usize = 1024;

/// The signs an address stands between when not in braces. A letter, a blank
/// or a bracket is more likely the text behind a macro without an argument.
const DELIMITERS: &[char] = &['|', '!', '+', '"', '/', '@', '='];

/// How the body of a code environment is read.
#[derive(Clone)]
pub(super) enum Code {
    /// As it is, in the language the declaration states.
    Raw(Option<String>),
    /// With the commands in it.
    WithCommands,
}

impl Parser<'_> {
    /// How the environment `base` is read; `None` when it holds no code.
    pub(super) fn code_environment(&mut self, base: &str, opt: Option<&str>) -> Option<Code> {
        if WITH_COMMANDS.contains(&base) {
            return Some(Code::WithCommands);
        }
        let code = if VERBATIM_ENVS.contains(&base) {
            Code::Raw(None)
        } else {
            self.declared_code.get(base)?.clone()
        };
        if opt.is_some_and(turns_commands_on) {
            return Some(Code::WithCommands);
        }
        Some(code)
    }

    /// Note the code environment that the macro `name` at the cursor declares.
    /// Its arguments are left to be read like those of any macro.
    pub(super) fn declare_code(&mut self, name: &str) {
        let after = &self.text[self.at..];
        let window = (0..=MAX_DECLARATION.min(after.len()))
            .rev()
            .find(|at| after.is_char_boundary(*at))
            .unwrap_or(0);
        let after = skip_ws_and_comments(&after[..window]);
        let (opt, after) = match scan_balanced_bracket(after) {
            Some((opt, after)) => (Some(opt), skip_ws_and_comments(after)),
            None => (None, after),
        };
        let Some((argument, rest)) = scan_balanced_brace(after) else {
            return;
        };
        let argument = argument.trim();
        let (environment, code) = if name == MINTED {
            let environment =
                opt.map_or_else(|| format!("{argument}code"), |opt| opt.trim().into());
            (environment, Code::Raw(Some(argument.to_owned())))
        } else if states_commands(rest) {
            (argument.to_owned(), Code::WithCommands)
        } else {
            (argument.to_owned(), Code::Raw(None))
        };
        self.declared_code.insert(environment, code);
    }

    /// True when a bracket behind `\begin{base}` is the start of the code, as
    /// in the output of R, and not of options: any where the environment has
    /// none, otherwise one on the next line. `lstlisting` looks for its
    /// options there too.
    pub(super) fn starts_with_code(&mut self, base: &str) -> bool {
        match base {
            "verbatim" | "spverbatim" | "alltt" => true,
            "lstlisting" => false,
            _ => {
                let mut rest = self.text[self.at..].trim_start_matches([' ', '\t']);
                // A comment takes its line end with it.
                while rest.starts_with('%') {
                    let next = rest.find('\n').map_or("", |end| &rest[end + 1..]);
                    rest = next.trim_start_matches([' ', '\t']);
                }
                !rest.starts_with('[') && self.code_environment(base, None).is_some()
            }
        }
    }

    /// The first `count` arguments of a `\multicolumn`, its columns among
    /// them, where the sign of a `\MakeShortVerb` is a rule as well.
    pub(super) fn arguments_without_code(&mut self, count: usize) -> Vec<Vec<Node>> {
        let sign = self.short_verb.take();
        let args = self.take_layout_nodes(count);
        self.short_verb = sign;
        args
    }

    /// The argument of `\path|..|` and its like, or of
    /// `\mintinline[..]{language}|..|`. `None` for one in braces.
    pub(super) fn delimited_argument(&mut self, name: &str) -> Option<Node> {
        let saved = self.at;
        if name == "mintinline" {
            let _ = self.take_opt();
            let _ = self.take_braced_raw();
        }
        let rest = &self.text[self.at..];
        let open = rest.chars().next().filter(|c| {
            // Behind its language, `\mintinline` has its code in any case.
            let any = name == "mintinline" && self.at > saved;
            DELIMITERS.contains(c) || (any && c.is_ascii_punctuation() && !"{}\\%".contains(*c))
        });
        let code = open.and_then(|open| {
            let body = &rest[open.len_utf8()..];
            code_end(body, open).map(|end| &body[..end])
        });
        let Some(code) = code else {
            self.at = saved;
            return None;
        };
        self.at += code.len() + 2;
        let text = Node::Text(code.to_owned());
        Some(simple_macro(name.to_owned(), vec![vec![text]]))
    }

    /// The column preamble of a table, in which the sign of a
    /// `\MakeShortVerb` is a rule. `None` when there is no such sign.
    pub(super) fn preamble_without_code(&mut self) -> Option<Node> {
        let sign = self.short_verb.take()?;
        let saved = self.at;
        self.skip_layout_gap();
        let preamble = if self.text[self.at..].starts_with('{') {
            self.at += 1;
            Some(Node::Group(self.group()))
        } else {
            self.at = saved;
            None
        };
        self.short_verb = Some(sign);
        preamble
    }

    /// Read `{\|}` or `\|` behind the macro that makes the sign start and
    /// end code, or that ends this.
    pub(super) fn short_verb(&mut self, name: &str) {
        let _ = self.take_opt();
        let rest = self.text[self.at..].trim_start();
        let (braced, rest) = match rest.strip_prefix('{') {
            Some(inner) => (true, inner),
            None => (false, rest),
        };
        let Some(rest) = rest.strip_prefix('\\') else {
            return;
        };
        let Some(sign) = rest.bytes().next().filter(u8::is_ascii_punctuation) else {
            return;
        };
        let after = &rest[1..];
        let after = match (braced, after.strip_prefix('}')) {
            (true, None) => return,
            (true, Some(after)) => after,
            (false, _) => after,
        };
        self.at = self.text.len() - after.len();
        // One that starts something of its own stays what it is.
        let free = !super::READ_APART.contains(&sign);
        self.short_verb =
            (free && matches!(name, "MakeShortVerb" | "DefineShortVerb")).then_some(sign);
    }

    /// The code between two of the signs `\MakeShortVerb` names, the cursor
    /// at the first.
    pub(super) fn short_code(&mut self) -> Option<Node> {
        let body = &self.text[self.at + 1..];
        let end = code_end(body, char::from(self.short_verb?))?;
        self.at += end + 2;
        Some(verb(body[..end].to_owned()))
    }
}

/// Inline code as the walk reads it.
pub(super) fn verb(code: String) -> Node {
    Node::Macro {
        name: "verb".to_owned(),
        opt: None,
        opt2: None,
        args: Vec::new(),
        raw_args: vec![code],
        shows: Shows::default(),
    }
}

/// True when one of the arguments at the start of `text` turns commands on.
fn states_commands(text: &str) -> bool {
    let mut rest = skip_ws_and_comments(text);
    while let Some((argument, tail)) =
        scan_balanced_brace(rest).or_else(|| scan_balanced_bracket(rest))
    {
        if turns_commands_on(argument) {
            return true;
        }
        rest = skip_ws_and_comments(tail);
    }
    false
}

/// True for a list of options with [`COMMANDS_ON`] among its keys.
fn turns_commands_on(options: &str) -> bool {
    // Most have none, and need no copy.
    options.contains(COMMANDS_ON)
        && split_top_level_commas(&strip_latex_comments(options))
            .iter()
            .any(|option| option.trim_start().starts_with(COMMANDS_ON))
}
