// SPDX-License-Identifier: Apache-2.0

//! Custom LaTeX macro definitions, expansion budget, and unmapped tally.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};

use super::MAX_ENV_NAME;
use super::vocab::{is_structural, is_table_rule};

/// Upper bound in bytes when scanning an optional `[default]` or `[...]`
/// argument so malformed inputs never trigger quadratic scans.
pub(super) const MAX_OPT_BYTES: usize = 4096;

/// Maximum nesting depth for chained custom macro expansions.
const MAX_MACRO_DEPTH: usize = 16;

/// A parsed `\newcommand`, `\renewcommand`, `\providecommand`, or zero-arg `\def`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CustomMacro {
    /// Total parameter count (`0..=9`).
    pub(super) num_args: u8,
    /// Default value for `#1` when declared with `[N][default]`.
    pub(super) opt_default: Option<String>,
    /// Raw LaTeX replacement body with `%` line comments stripped.
    pub(super) body: String,
}

impl CustomMacro {
    /// True when a call to `name` is read as the built-in macro although
    /// the document redefines it. Only `\label` and the table rules are:
    /// they print nothing, but a label still names its block and a rule
    /// still has arguments to drop. A definition that takes other arguments
    /// than the built-in macro is captured, or they would read as text.
    pub(super) fn reads_as_built_in(&self, name: &str) -> bool {
        let braced = self
            .num_args
            .saturating_sub(u8::from(self.opt_default.is_some()));
        (name == "label" && braced <= 1) || (is_table_rule(name) && self.num_args == 0)
    }
}

/// Remove unescaped LaTeX `%` line comments from `raw`, keeping `\%` intact.
pub(super) fn strip_latex_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.char_indices().peekable();
    let mut backslashes = 0usize;
    while let Some((_, c)) = chars.next() {
        match c {
            '\\' => {
                backslashes += 1;
                out.push(c);
            }
            '%' if backslashes.is_multiple_of(2) => {
                backslashes = 0;
                while let Some(&(_, next)) = chars.peek() {
                    if next == '\n' {
                        break;
                    }
                    chars.next();
                }
            }
            _ => {
                backslashes = 0;
                out.push(c);
            }
        }
    }
    out
}

/// Advance past ASCII whitespace and `%...\n` line comments.
fn skip_ws_and_comments(mut rest: &str) -> &str {
    loop {
        let trimmed = rest.trim_start();
        if let Some(comment) = trimmed.strip_prefix('%') {
            rest = comment.find('\n').map_or("", |end| &comment[end + 1..]);
        } else {
            return trimmed;
        }
    }
}

/// Read the macro name (`{\foo}` or `\foo`) at the start of a definition.
fn parse_def_name(after: &str) -> Option<(&str, &str)> {
    let after = skip_ws_and_comments(after);
    let (raw_name, tail) = if let Some(braced) = after.strip_prefix('{') {
        let window = braced
            .char_indices()
            .nth(MAX_ENV_NAME)
            .map_or(braced.len(), |(offset, _)| offset);
        let close = braced[..window].find('}')?;
        (braced[..close].trim(), &braced[close + 1..])
    } else {
        let unescaped = after.strip_prefix('\\')?;
        let letters = unescaped
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .count();
        (&after[..1 + letters], &after[1 + letters..])
    };
    let name = raw_name.trim_start_matches('\\');
    (!name.is_empty()).then_some((name, tail))
}

/// Read a balanced `[...]` group, tracking `{...}` and `\[`/`\]`/`%` comments.
pub(super) fn scan_balanced_bracket(rest: &str) -> Option<(&str, &str)> {
    let inner_start = rest.strip_prefix('[')?;
    let mut bracket_depth = 1usize;
    let mut brace_depth = 0usize;
    let mut backslashes = 0usize;
    let mut chars = inner_start.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if index >= MAX_OPT_BYTES {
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
            '{' if backslashes.is_multiple_of(2) => brace_depth += 1,
            '}' if backslashes.is_multiple_of(2) => {
                brace_depth = brace_depth.saturating_sub(1);
            }
            '[' if backslashes.is_multiple_of(2) && brace_depth == 0 => bracket_depth += 1,
            ']' if backslashes.is_multiple_of(2) && brace_depth == 0 => {
                bracket_depth -= 1;
                if bracket_depth == 0 {
                    return Some((&inner_start[..index], &inner_start[index + 1..]));
                }
            }
            _ => {}
        }
        backslashes = 0;
    }
    None
}

/// Read a balanced `{...}` group, respecting `\{`, `\}`, `\\`, and `%` comments.
pub(super) fn scan_balanced_brace(rest: &str) -> Option<(&str, &str)> {
    let braced = rest.strip_prefix('{')?;
    let mut depth = 1usize;
    let mut backslashes = 0usize;
    let mut chars = braced.char_indices().peekable();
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
                    return Some((&braced[..index], &braced[index + 1..]));
                }
            }
            _ => {}
        }
        backslashes = 0;
    }
    None
}

/// Collect `\newcommand`, `\renewcommand`, `\providecommand` (`0..=9` args
/// with optional `[default]`), and zero-arg `\def\name{body}`.
///
/// Delimited or parameterized `\def` declarations stay in `opaque` so
/// user names still shadow built-in kernel macros without wrong expansion.
pub(super) fn collect_newcommands(
    text: &str,
    macros: &mut HashMap<String, CustomMacro>,
    opaque: &mut HashSet<String>,
) {
    if !text.contains('}') {
        // Without a closing brace no macro body can complete; still record
        // delimited `\def\name` names in O(N) via ASCII scan.
        scan_def_commands(text, macros, opaque);
        return;
    }
    for (keyword, overwrite) in [
        ("\\newcommand", true),
        ("\\renewcommand", true),
        ("\\providecommand", false),
    ] {
        scan_newcommand_keyword(text, keyword, overwrite, macros, opaque);
    }
    scan_def_commands(text, macros, opaque);
}

fn scan_newcommand_keyword(
    text: &str,
    keyword: &str,
    overwrite: bool,
    macros: &mut HashMap<String, CustomMacro>,
    opaque: &mut HashSet<String>,
) {
    let mut rest = text;
    while let Some(hit) = rest.find(keyword) {
        let after = &rest[hit + keyword.len()..];
        rest = after;
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        {
            continue;
        }
        let after = after.strip_prefix('*').unwrap_or(after);
        let Some((name, mut tail)) = parse_def_name(after) else {
            continue;
        };
        tail = skip_ws_and_comments(tail);
        let mut num_args = 0u8;
        if tail.starts_with('[') {
            let Some((count_str, after_count)) = scan_balanced_bracket(tail) else {
                opaque.insert(name.to_owned());
                continue;
            };
            let Ok(count) = count_str.trim().parse::<u8>() else {
                opaque.insert(name.to_owned());
                continue;
            };
            if count > 9 {
                opaque.insert(name.to_owned());
                continue;
            }
            num_args = count;
            tail = skip_ws_and_comments(after_count);
        }
        let mut opt_default = None;
        if num_args > 0 && tail.starts_with('[') {
            let Some((default_raw, after_default)) = scan_balanced_bracket(tail) else {
                opaque.insert(name.to_owned());
                continue;
            };
            opt_default = Some(strip_latex_comments(default_raw));
            tail = skip_ws_and_comments(after_default);
        }
        if !tail.starts_with('{') {
            continue;
        }
        let Some((raw_body, after_body)) = scan_balanced_brace(tail) else {
            // An unbalanced body runs to EOF; stop rescanning this keyword.
            break;
        };
        let should_insert = overwrite || !macros.contains_key(name);
        if should_insert {
            opaque.remove(name);
            macros.insert(
                name.to_owned(),
                CustomMacro {
                    num_args,
                    opt_default,
                    body: strip_latex_comments(raw_body),
                },
            );
        }
        rest = after_body;
    }
}

fn scan_def_commands(
    text: &str,
    macros: &mut HashMap<String, CustomMacro>,
    opaque: &mut HashSet<String>,
) {
    let mut rest = text;
    while let Some(hit) = rest.find("\\def") {
        let after = &rest[hit + 4..];
        rest = after;
        if !after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_whitespace() || c == '\\')
        {
            continue;
        }
        let after = skip_ws_and_comments(after);
        let Some(unescaped) = after.strip_prefix('\\') else {
            continue;
        };
        let letters = unescaped
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .count();
        if letters == 0 {
            continue;
        }
        let name = &unescaped[..letters];
        let tail = skip_ws_and_comments(&unescaped[letters..]);
        if !tail.starts_with('{') {
            opaque.insert(name.to_owned());
            continue;
        }
        let Some((raw_body, after_body)) = scan_balanced_brace(tail) else {
            break;
        };
        opaque.remove(name);
        macros.insert(
            name.to_owned(),
            CustomMacro {
                num_args: 0,
                opt_default: None,
                body: strip_latex_comments(raw_body),
            },
        );
        rest = after_body;
    }
}

/// Substitute `#1..#9` (and `##` -> `#`) in `body` in a single pass so values
/// produced for `#1` cannot accidentally match `#2`.
pub(super) fn substitute_macro_body(body: &str, raw_args: &[String]) -> String {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '#' {
            match chars.peek().copied() {
                Some('#') => {
                    chars.next();
                    out.push('#');
                }
                Some(digit @ '1'..='9') => {
                    chars.next();
                    let index = (digit as usize) - ('1' as usize);
                    if let Some(arg) = raw_args.get(index) {
                        out.push_str(arg);
                    }
                }
                _ => out.push('#'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

// ----------------------------------------------------------- text flatten

/// The smallest `\newcommand` expansion budget, in expanded bytes.
const MIN_EXPANSION_BUDGET: usize = 1 << 20;

/// The expansion budget per input byte, past the minimum.
const EXPANSION_BUDGET_PER_BYTE: usize = 4;

/// Releases an active macro name when expansion returns.
pub(super) struct ActiveGuard<'a> {
    active: &'a RefCell<HashSet<String>>,
    name: String,
}

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.active.borrow_mut().remove(&self.name);
    }
}

/// Custom macro definitions, cycle/budget tracking, unmapped tally, and
/// deferred footnotes/captions.
#[derive(Default)]
pub(super) struct Macros {
    pub(super) defs: HashMap<String, CustomMacro>,
    /// Macro names currently mid-expansion to stop recursive loops at one pass.
    active: RefCell<HashSet<String>>,
    /// Expanded bytes still allowed to expand.
    pub(super) budget: Cell<usize>,
    /// Uses left unexpanded because the budget ran out.
    pub(super) starved: Cell<u64>,
    /// Names the document defines in a form the reader does not expand
    /// (parameterized `\def`).
    pub(super) opaque: HashSet<String>,
    /// Macros flattened with no mapping, by name.
    pub(super) unmapped: RefCell<Unmapped>,
    /// Footnotes minted so far, by the walk and the flattener alike, so
    /// every marker and anchor is unique.
    pub(super) footnotes: Cell<u32>,
    /// Footnotes and captions the flattener met inside text it folded into
    /// one block, waiting for the walk to emit them after that block.
    pub(super) notes: RefCell<Vec<Flattened>>,
}

/// A block the flattener met inside text and could not place inline.
pub(super) enum Flattened {
    /// A `\footnote`, `\marginpar`, `\thanks`, or `\altaffiliation` body,
    /// under the anchor its marker points at.
    Footnote { key: String, text: String },
    /// A `\caption` met inside flattened text.
    Caption(String),
}

/// How many distinct unmapped macro names one parse reports by name.
pub(super) const MAX_UNMAPPED_NAMES: usize = 32;

/// The longest macro name reported by name.
pub(super) const MAX_UNMAPPED_NAME_LEN: usize = 64;

/// Macros that flattened to nothing because the reader has no mapping for them.
#[derive(Default)]
pub(super) struct Unmapped {
    /// Uses by macro name, for the first [`MAX_UNMAPPED_NAMES`] names.
    pub(super) names: BTreeMap<String, u64>,
    /// Uses of every name past the bound, and of names too long to print.
    pub(super) others: u64,
}

impl Unmapped {
    pub(super) fn record(&mut self, name: &str) {
        if name.len() > MAX_UNMAPPED_NAME_LEN {
            self.others += 1;
        } else if let Some(count) = self.names.get_mut(name) {
            *count += 1;
        } else if self.names.len() < MAX_UNMAPPED_NAMES {
            self.names.insert(name.to_owned(), 1);
        } else {
            self.others += 1;
        }
    }
}

impl Macros {
    pub(super) fn with_opaque(
        defs: HashMap<String, CustomMacro>,
        opaque: HashSet<String>,
        input_len: usize,
    ) -> Self {
        Self {
            defs,
            active: RefCell::default(),
            opaque,
            budget: Cell::new(
                input_len
                    .saturating_mul(EXPANSION_BUDGET_PER_BYTE)
                    .max(MIN_EXPANSION_BUDGET),
            ),
            starved: Cell::new(0),
            unmapped: RefCell::default(),
            footnotes: Cell::new(0),
            notes: RefCell::default(),
        }
    }

    /// The anchor a footnote body carries when the source names none, and
    /// the marker its reference leaves in the text.
    pub(super) fn footnote_key(&self) -> (String, String) {
        let n = self.footnotes.get() + 1;
        self.footnotes.set(n);
        (format!("footnote-{n}"), n.to_string())
    }

    /// True when the document itself defines `name`.
    pub(super) fn defines(&self, name: &str) -> bool {
        self.defs.contains_key(name) || self.opaque.contains(name)
    }

    /// True when the document's definition of `name` replaces the built-in
    /// reading. The reader captured the arguments of such a call for the
    /// definition, so a built-in reading would find none and lose the text.
    ///
    /// Two kinds of name keep the built-in reading, because no text is lost
    /// by it and the definition would print what is not document text:
    /// `\label` and the table rules, which print nothing, and a block macro
    /// redefined without parameters
    /// (`\renewcommand{\section}{\@startsection...}`), which only restyles.
    pub(super) fn overrides(&self, name: &str) -> bool {
        self.defs.get(name).is_some_and(|spec| {
            let prints_nothing = name == "label" || is_table_rule(name);
            let restyles = is_structural(name) && spec.num_args == 0;
            !prints_nothing && !restyles
        })
    }

    /// Expand a custom macro call if defined, not already active, within
    /// depth, and within budget, returning an RAII guard that releases `name`.
    pub(super) fn try_expand(
        &self,
        name: &str,
        raw_args: &[String],
    ) -> Option<(String, ActiveGuard<'_>)> {
        let expanded = self.enter_expansion(name, raw_args)?;
        Some((
            expanded,
            ActiveGuard {
                active: &self.active,
                name: name.to_owned(),
            },
        ))
    }

    /// Begin a custom macro expansion without holding a borrow on `self`.
    /// Callers must pair a `Some` return with [`Self::exit_expansion`].
    pub(super) fn enter_expansion(&self, name: &str, raw_args: &[String]) -> Option<String> {
        let spec = self.defs.get(name)?;
        {
            let active = self.active.borrow();
            if active.contains(name) || active.len() >= MAX_MACRO_DEPTH {
                return None;
            }
        }
        let expanded = substitute_macro_body(&spec.body, raw_args);
        if !self.spend(expanded.len().max(1)) {
            return None;
        }
        self.active.borrow_mut().insert(name.to_owned());
        Some(expanded)
    }

    /// Release an active macro name registered by [`Self::enter_expansion`].
    pub(super) fn exit_expansion(&self, name: &str) {
        self.active.borrow_mut().remove(name);
    }

    /// Draw `cost` bytes from the budget; false (and counted) when spent.
    pub(super) fn spend(&self, cost: usize) -> bool {
        let left = self.budget.get();
        if cost > left {
            self.starved.set(self.starved.get() + 1);
            return false;
        }
        self.budget.set(left - cost);
        true
    }
}
