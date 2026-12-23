// SPDX-License-Identifier: Apache-2.0

//! The arguments of LaTeX macros: groups, brackets, lengths, names, and the
//! blanks and comments TeX lets stand between them.

use super::super::MAX_ENV_NAME;
use super::super::macros::MAX_OPT_BYTES;
use super::{Node, Parser, simple_macro};

impl Parser<'_> {
    pub(super) fn take_braced_nodes(&mut self, count: usize) -> Vec<Vec<Node>> {
        self.take_groups(count, Self::skip_ws)
    }

    /// Brace groups that may each follow comments and one line end.
    pub(super) fn take_layout_nodes(&mut self, count: usize) -> Vec<Vec<Node>> {
        self.take_groups(count, Self::skip_layout_gap)
    }

    /// An optional `[..]` that may follow comments and one line end.
    pub(super) fn take_layout_opt(&mut self) -> Option<String> {
        let saved = self.at;
        self.skip_layout_gap();
        let opt = self.take_opt();
        if opt.is_none() {
            self.at = saved;
        }
        opt
    }

    pub(super) fn take_groups(&mut self, count: usize, skip_gap: fn(&mut Self)) -> Vec<Vec<Node>> {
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
    pub(super) fn skip_args(&mut self, spec: &str) {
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
    pub(super) fn skip_control_sequence(&mut self) -> bool {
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
    pub(super) fn skip_assigned_value(&mut self) {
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
    pub(super) fn skip_row_space(&mut self) {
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

    /// The code of `\verb|..|` or `\lstinline[..]{..}`, on one line.
    pub(super) fn take_verb(&mut self, name: &str) -> Option<String> {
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
    pub(super) fn take_url(&mut self) -> Option<String> {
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

    pub(super) fn consume_def_declaration(&mut self) {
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

    pub(super) fn take_custom_args(
        &mut self,
        num_args: u8,
        opt_default: Option<&str>,
    ) -> Vec<String> {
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

    pub(super) fn take_single_cs_token(&mut self) -> String {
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

    pub(super) fn consume_layout_args(&mut self, spec: &str) {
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
    pub(super) fn take_opt(&mut self) -> Option<String> {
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
    pub(super) fn take_paren_trim(&mut self) -> Option<String> {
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
    pub(super) fn take_braced_raw(&mut self) -> Option<String> {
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
    pub(super) fn take_until(&mut self, close: char) -> Option<String> {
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

    pub(super) fn scan_until(&mut self, close: char) -> Option<String> {
        let end = self.text[self.at..].find(close)?;
        let inner = self.text[self.at..self.at + end].to_owned();
        self.at += end + close.len_utf8();
        Some(inner)
    }

    pub(super) fn skip_ws(&mut self) {
        while self.text[self.at..].starts_with([' ', '\t']) {
            self.at += 1;
        }
    }

    /// Skip spaces, tabs, `%...\n` comments, and at most one line break.
    pub(super) fn skip_inline_arg_gap(&mut self) {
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
    pub(super) fn skip_layout_gap(&mut self) {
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
    pub(super) fn skip_blanks(&mut self) {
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

    pub(super) fn accent_base(&mut self) -> Vec<Vec<Node>> {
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
