// SPDX-License-Identifier: Apache-2.0

//! Code, which LaTeX prints as it is written: the environments and the
//! inline forms of the packages, and those a document declares.

use std::collections::HashMap;

use super::{Node, Parser, simple_macro};
use crate::latex::macros::{code_end, scan_balanced_brace, scan_balanced_bracket};
use crate::latex::shows::Shows;
use crate::latex::vocab::VERBATIM_ENVS;

/// Code environments in which commands still work, so that only the
/// characters are read as written.
const CODE_WITH_COMMANDS: &[&str] = &["alltt", "code", "semiverbatim", "Highlighting"];

/// The option of a `Verbatim`, as `commandchars=\\\{\}`, that turns the
/// commands in it on.
const COMMANDS_ON: &str = "commandchars";

/// The macros that declare a code environment, all as `[..]{name}`. That of
/// `\newminted` is `[name]{language}`, and its name the language and `code`.
const DECLARATIONS: &[&str] = &[
    "\\lstnewenvironment",
    "\\DefineVerbatimEnvironment",
    "\\newtcblisting",
    MINTED,
];
const MINTED: &str = "\\newminted";

/// How far behind a declaration its name is looked for, so that many of
/// them with no end do not each read the rest of the document.
const MAX_DECLARATION: usize = 1024;

/// The signs inline code stands between. A letter, a blank or a bracket is
/// more likely the text behind a macro without an argument.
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
        if CODE_WITH_COMMANDS.contains(&base) {
            return Some(Code::WithCommands);
        }
        let code = if VERBATIM_ENVS.contains(&base) {
            Code::Raw(None)
        } else {
            let text = self.text;
            let declared = self
                .declared_code
                .get_or_insert_with(|| declared_environments(text));
            declared.get(base)?.clone()
        };
        if opt.is_some_and(|opt| opt.contains(COMMANDS_ON)) {
            return Some(Code::WithCommands);
        }
        Some(code)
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
        let open = rest.chars().next().filter(|c| DELIMITERS.contains(c));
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

/// The code environments `text` declares, each with its language.
fn declared_environments(text: &str) -> HashMap<String, Code> {
    let mut declared = HashMap::new();
    for keyword in DECLARATIONS {
        for after in text.split(keyword).skip(1) {
            let window = (0..=MAX_DECLARATION.min(after.len()))
                .rev()
                .find(|at| after.is_char_boundary(*at))
                .unwrap_or(0);
            let after = after[..window].trim_start_matches(['*', ' ', '\t', '\n']);
            let (opt, after) = match scan_balanced_bracket(after) {
                Some((opt, after)) => (Some(opt), after.trim_start()),
                None => (None, after),
            };
            let Some((name, options)) = scan_balanced_brace(after) else {
                continue;
            };
            let name = name.trim();
            if *keyword == MINTED {
                let environment =
                    opt.map_or_else(|| format!("{name}code"), |opt| opt.trim().into());
                declared.insert(environment, Code::Raw(Some(name.to_owned())));
            } else {
                let code = if states_commands(options) {
                    Code::WithCommands
                } else {
                    Code::Raw(None)
                };
                declared.insert(name.to_owned(), code);
            }
        }
    }
    declared
}

/// True when one of the arguments at the start of `text` turns commands on.
fn states_commands(text: &str) -> bool {
    let mut rest = text.trim_start();
    while let Some((argument, tail)) =
        scan_balanced_brace(rest).or_else(|| scan_balanced_bracket(rest))
    {
        if argument.contains(COMMANDS_ON) {
            return true;
        }
        rest = tail.trim_start();
    }
    false
}
