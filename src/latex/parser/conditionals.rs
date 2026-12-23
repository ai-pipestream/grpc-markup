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

/// How the names of the tests begin that packages such as `ifthen` and
/// `etoolbox` define. They take their branches as arguments and know no
/// `\fi`.
const ARGUMENT_TESTS: &[&str] = &[
    "ifthen",
    "ifdef",
    "ifcs",
    "ifundef",
    "ifstr",
    "ifblank",
    "ifnum",
    "ifdim",
    "ifbool",
    "iftoggle",
    "ifinlist",
    "ifrmnum",
    "ifltxcounter",
    "ifpatchable",
];

impl Parser<'_> {
    /// Skip what `\iffalse` switches off: to its `\else` or its `\fi`, past
    /// the conditionals inside.
    ///
    /// When an inner name was no conditional after all, its `\fi` is never
    /// found. The text goes on after the last `\fi` then, because dropping
    /// the rest of the document would be the larger error.
    pub(super) fn skip_false_branch(&mut self) {
        let mut depth = 0usize;
        let mut last_fi = None;
        while let Some(hit) = self.text[self.at..].find(['\\', '%']) {
            let found = &self.text[self.at + hit..];
            if found.starts_with('%') {
                self.at += hit + found.find('\n').unwrap_or(found.len());
                continue;
            }
            let name = &found[1..];
            let letters = name
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(name.len());
            self.at += hit + 1 + letters;
            match &name[..letters] {
                "" => self.at += name.chars().next().map_or(0, char::len_utf8),
                "fi" | "else" if depth == 0 => return,
                "fi" => {
                    depth -= 1;
                    last_fi = Some(self.at);
                }
                other if other.starts_with("if") && self.opens_conditional(other) => depth += 1,
                _ => {}
            }
        }
        self.at = last_fi.unwrap_or(self.text.len());
    }

    /// True when `name`, which the cursor stands behind, runs to a `\fi`.
    /// A name nobody here knows is one a class declares, such as
    /// `\ifCLASSINFOpdf`, unless a group follows it.
    fn opens_conditional(&mut self, name: &str) -> bool {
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
        name != "iff"
            && !ARGUMENT_TESTS.iter().any(|test| name.starts_with(test))
            && !text[self.at..]
                .trim_start_matches([' ', '\t'])
                .starts_with('{')
    }
}

/// The names `\newif` declares in `text`.
fn declared_conditionals(text: &str) -> HashSet<&str> {
    text.split("\\newif")
        .skip(1)
        .filter_map(|after| {
            let name = after
                .trim_start_matches([' ', '\t', '{'])
                .strip_prefix('\\')?;
            let letters = name
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(name.len());
            Some(&name[..letters])
        })
        .collect()
}
