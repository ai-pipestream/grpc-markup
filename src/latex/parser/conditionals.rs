// SPDX-License-Identifier: Apache-2.0

//! The text TeX conditionals switch off.

use std::collections::HashSet;

use super::Parser;

/// The conditionals of TeX and its engines: each one runs to a `\fi`.
const CONDITIONALS: &[&str] = &[
    "if",
    "ifcat",
    "ifnum",
    "ifdim",
    "ifodd",
    "ifvmode",
    "ifhmode",
    "ifmmode",
    "ifinner",
    "ifvoid",
    "ifhbox",
    "ifvbox",
    "ifx",
    "ifeof",
    "iftrue",
    "iffalse",
    "ifcase",
    "ifdefined",
    "ifcsname",
    "iffontchar",
    "ifincsname",
    "ifabsnum",
    "ifabsdim",
    "ifprimitive",
];

/// The tests of `ifthen` and `etoolbox`. They take their branches as
/// arguments and know no `\fi`.
const ARGUMENT_TESTS: &[&str] = &[
    "ifthenelse",
    "ifdef",
    "ifcsdef",
    "ifundef",
    "ifcsundef",
    "ifdefmacro",
    "ifcsmacro",
    "ifdefparam",
    "ifcsparam",
    "ifdefprefix",
    "ifcsprefix",
    "ifdefprotected",
    "ifcsprotected",
    "ifdefltxprotect",
    "ifcsltxprotect",
    "ifdefempty",
    "ifcsempty",
    "ifdefvoid",
    "ifcsvoid",
    "ifdefequal",
    "ifcsequal",
    "ifdefstring",
    "ifcsstring",
    "ifdefstrequal",
    "ifcsstrequal",
    "ifdefcounter",
    "ifcscounter",
    "ifltxcounter",
    "ifdeflength",
    "ifcslength",
    "ifdefdimen",
    "ifcsdimen",
    "ifstrequal",
    "ifstrempty",
    "ifblank",
    "ifnumcomp",
    "ifnumequal",
    "ifnumgreater",
    "ifnumless",
    "ifnumodd",
    "ifdimcomp",
    "ifdimequal",
    "ifdimgreater",
    "ifdimless",
    "ifboolexpr",
    "ifboolexpe",
    "ifbool",
    "iftoggle",
    "ifinlist",
    "ifinlistcs",
    "ifrmnum",
    "ifpatchable",
];

/// How often a scan for the matching `\fi` may run to the end of the text
/// and find none. Each such scan reads all of the rest, so past these the
/// next `\fi` is taken.
const MAX_FAILED_SCANS: u8 = 8;

/// Which names a scan counts as conditionals.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Count {
    /// The known ones, and those that look like one a class declares, such
    /// as `\ifCLASSINFOpdf`.
    Likely,
    /// Those of TeX and those the document declares.
    Known,
    None,
}

impl Parser<'_> {
    /// Skip what `\iffalse` switches off: to its `\else` or its `\fi`, past
    /// the conditionals inside.
    ///
    /// When an inner name was no conditional after all, there is one `\fi`
    /// too few. Then only the names that are known to be conditionals count,
    /// and at last none, so that text is never lost past the next `\fi`.
    pub(super) fn skip_false_branch(&mut self) {
        let start = self.at;
        for count in [Count::Likely, Count::Known, Count::None] {
            if count != Count::None && self.failed_scans >= MAX_FAILED_SCANS {
                continue;
            }
            if self.skip_to_fi(count) {
                return;
            }
            self.failed_scans = self.failed_scans.saturating_add(1);
            self.at = start;
        }
        self.at = self.text.len();
    }

    /// Move behind the matching `\fi` or `\else`; false when there is none.
    fn skip_to_fi(&mut self, count: Count) -> bool {
        let mut depth = 0usize;
        while let Some(hit) = self.text[self.at..].find(['\\', '%']) {
            let found = &self.text[self.at + hit..];
            if found.starts_with('%') {
                self.at += hit + found.find('\n').unwrap_or(found.len());
                continue;
            }
            let name = &found[1..];
            let letters = letters(name);
            self.at += hit + 1 + letters;
            match &name[..letters] {
                "" => self.at += name.chars().next().map_or(0, char::len_utf8),
                "fi" | "else" if depth == 0 => return true,
                "fi" => depth -= 1,
                // `\newif\ifdraft` declares a name and tests nothing.
                "newif" => {
                    let rest = self.text[self.at..].trim_start();
                    if let Some(name) = rest.strip_prefix('\\') {
                        self.at = self.text.len() - name.len() + self::letters(name);
                    }
                }
                other if other.starts_with("if") && self.opens_conditional(other, count) => {
                    depth += 1;
                }
                _ => {}
            }
        }
        false
    }

    /// True when `name`, which the cursor stands behind, runs to a `\fi`.
    /// A name nobody here knows is one a class declares, unless an argument
    /// follows it.
    fn opens_conditional(&mut self, name: &str, count: Count) -> bool {
        if count == Count::None {
            return false;
        }
        if CONDITIONALS.contains(&name) {
            return true;
        }
        let text = self.text;
        let declared = self
            .declared_ifs
            .get_or_insert_with(|| declared_conditionals(text));
        if declared.contains(name) {
            return true;
        }
        count == Count::Likely
            && name != "iff"
            && !ARGUMENT_TESTS.contains(&name)
            && !text[self.at..]
                .trim_start_matches([' ', '\t'])
                .starts_with(['{', '['])
    }
}

/// How many letters `text` starts with.
fn letters(text: &str) -> usize {
    text.find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(text.len())
}

/// The names `\newif` declares in `text`.
fn declared_conditionals(text: &str) -> HashSet<&str> {
    text.split("\\newif")
        .skip(1)
        .filter_map(|after| {
            let name = after
                .trim_start_matches([' ', '\t', '{'])
                .strip_prefix('\\')?;
            Some(&name[..letters(name)])
        })
        .collect()
}
