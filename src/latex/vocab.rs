// SPDX-License-Identifier: Apache-2.0

//! LaTeX keyword tables, symbols, accents, and environment categories.

use crate::proto::v1 as pb;
use crate::spans::Mark;

/// Heading macros and their docling levels.
pub(super) const HEADINGS: &[(&str, u32)] = &[
    ("part", 1),
    ("chapter", 1),
    ("section", 1),
    ("subsection", 2),
    ("subsubsection", 3),
    ("paragraph", 4),
    ("subparagraph", 5),
];

/// Macros whose single argument flattens to its own text, each with the
/// run that argument carries. The macro name is an exact styling signal;
/// the ones with no run (`\textsf`, `\mbox`) say nothing the wire models.
pub(super) const TEXT_WRAPPERS: &[(&str, Option<pb::SpanStyle>)] = &[
    ("textbf", Some(pb::SpanStyle::Bold)),
    ("textit", Some(pb::SpanStyle::Italic)),
    ("emph", Some(pb::SpanStyle::Italic)),
    ("texttt", Some(pb::SpanStyle::Code)),
    ("underline", Some(pb::SpanStyle::Underline)),
    ("textsc", Some(pb::SpanStyle::SmallCaps)),
    ("textsf", None),
    ("textrm", None),
    ("textnormal", None),
    ("mbox", None),
];

/// True when a macro wraps text it does not otherwise change.
pub(super) fn is_text_wrapper(name: &str) -> bool {
    TEXT_WRAPPERS.iter().any(|(wrapper, _)| *wrapper == name)
}

/// The run one text wrapper puts over its argument.
pub(super) fn wrapper_mark(name: &str) -> Option<Mark> {
    TEXT_WRAPPERS
        .iter()
        .find(|(wrapper, _)| *wrapper == name)
        .and_then(|(_, style)| *style)
        .map(Mark::style)
}

/// Citation and reference macros, each with what its key points at. The
/// keys used to become the string `[key]`, which nothing could read back.
pub(super) const CITATIONS: &[(&str, pb::ReferenceKind)] = &[
    ("cite", pb::ReferenceKind::Citation),
    ("citep", pb::ReferenceKind::Citation),
    ("citet", pb::ReferenceKind::Citation),
    ("citealt", pb::ReferenceKind::Citation),
    ("citealp", pb::ReferenceKind::Citation),
    ("citeauthor", pb::ReferenceKind::Citation),
    ("citeyear", pb::ReferenceKind::Citation),
    ("citeyearpar", pb::ReferenceKind::Citation),
    ("Cite", pb::ReferenceKind::Citation),
    ("Citep", pb::ReferenceKind::Citation),
    ("Citet", pb::ReferenceKind::Citation),
    ("Citealt", pb::ReferenceKind::Citation),
    ("Citealp", pb::ReferenceKind::Citation),
    ("Citeauthor", pb::ReferenceKind::Citation),
    ("Citeyear", pb::ReferenceKind::Citation),
    ("Citeyearpar", pb::ReferenceKind::Citation),
    ("ref", pb::ReferenceKind::CrossRef),
    ("Ref", pb::ReferenceKind::CrossRef),
    ("pageref", pb::ReferenceKind::CrossRef),
    ("autoref", pb::ReferenceKind::CrossRef),
    ("cref", pb::ReferenceKind::CrossRef),
    ("Cref", pb::ReferenceKind::CrossRef),
    ("vref", pb::ReferenceKind::CrossRef),
    ("Vref", pb::ReferenceKind::CrossRef),
    ("nameref", pb::ReferenceKind::CrossRef),
    ("Nameref", pb::ReferenceKind::CrossRef),
    ("eqref", pb::ReferenceKind::EquationRef),
];

/// What a citation or cross-reference macro's key points at.
pub(super) fn citation_kind(name: &str) -> Option<pb::ReferenceKind> {
    CITATIONS
        .iter()
        .find(|(macro_name, _)| *macro_name == name)
        .map(|(_, kind)| *kind)
}

/// Escaped characters that are their own macro name.
pub(super) const ESCAPED: &[&str] = &["&", "%", "$", "#", "_", "{", "}"];

/// One accent macro: the combining mark it puts on its base letter, the
/// character it is with no base (`\~{}` is how LaTeX writes a tilde), and
/// whether it sits above the letter, where it replaces the dot of a
/// dotless `\i` or `\j`.
pub(super) struct Accent {
    name: &'static str,
    combining: char,
    alone: Option<char>,
    above: bool,
}

/// The accent macros of the LaTeX kernel.
pub(super) const ACCENTS: &[Accent] = &[
    accent("`", '\u{300}', Some('`'), true),
    accent("'", '\u{301}', Some('´'), true),
    accent("^", '\u{302}', Some('^'), true),
    accent("~", '\u{303}', Some('~'), true),
    accent("\"", '\u{308}', Some('¨'), true),
    accent("=", '\u{304}', Some('¯'), true),
    accent(".", '\u{307}', Some('˙'), true),
    accent("u", '\u{306}', Some('˘'), true),
    accent("v", '\u{30c}', Some('ˇ'), true),
    accent("H", '\u{30b}', Some('˝'), true),
    accent("r", '\u{30a}', Some('˚'), true),
    accent("c", '\u{327}', Some('¸'), false),
    accent("k", '\u{328}', Some('˛'), false),
    accent("d", '\u{323}', None, false),
    accent("b", '\u{331}', None, false),
    accent("t", '\u{361}', None, false),
];

pub(super) const fn accent(
    name: &'static str,
    combining: char,
    alone: Option<char>,
    above: bool,
) -> Accent {
    Accent {
        name,
        combining,
        alone,
        above,
    }
}

/// The accent a macro name is, when it is one.
pub(super) fn accent_named(name: &str) -> Option<&'static Accent> {
    ACCENTS.iter().find(|accent| accent.name == name)
}

/// `base` with `accent` on its first letter, composed to the single code
/// point Unicode has for the pair when it has one.
pub(super) fn accented(accent: &Accent, base: &str) -> String {
    let mut rest = base.chars();
    let Some(first) = rest.next() else {
        return accent.alone.map(String::from).unwrap_or_default();
    };
    let first = match first {
        'ı' if accent.above => 'i',
        'ȷ' if accent.above => 'j',
        other => other,
    };
    let mut out = String::with_capacity(base.len() + accent.combining.len_utf8());
    match unicode_normalization::char::compose(first, accent.combining) {
        Some(composed) => out.push(composed),
        None => {
            out.push(first);
            out.push(accent.combining);
        }
    }
    out.push_str(rest.as_str());
    out
}

/// Argument-less macros that stand for text: the letters and signs LaTeX
/// spells as commands. Each maps to the characters it prints.
pub(super) const SYMBOLS: &[(&str, &str)] = &[
    ("ss", "ß"),
    ("SS", "SS"),
    ("ae", "æ"),
    ("AE", "Æ"),
    ("oe", "œ"),
    ("OE", "Œ"),
    ("o", "ø"),
    ("O", "Ø"),
    ("aa", "å"),
    ("AA", "Å"),
    ("l", "ł"),
    ("L", "Ł"),
    ("i", "ı"),
    ("j", "ȷ"),
    ("dh", "ð"),
    ("DH", "Ð"),
    ("th", "þ"),
    ("TH", "Þ"),
    ("dj", "đ"),
    ("DJ", "Đ"),
    ("ng", "ŋ"),
    ("NG", "Ŋ"),
    ("S", "§"),
    ("P", "¶"),
    ("dag", "†"),
    ("ddag", "‡"),
    ("copyright", "©"),
    ("pounds", "£"),
    ("euro", "€"),
    ("ldots", "…"),
    ("dots", "…"),
    ("slash", "/"),
    ("LaTeX", "LaTeX"),
    ("LaTeXe", "LaTeX2e"),
    ("TeX", "TeX"),
    ("textasciicircum", "^"),
    ("textasciitilde", "~"),
    ("textbackslash", "\\"),
    ("textbar", "|"),
    ("textbraceleft", "{"),
    ("textbraceright", "}"),
    ("textbullet", "•"),
    ("textcopyright", "©"),
    ("textdagger", "†"),
    ("textdaggerdbl", "‡"),
    ("textdegree", "°"),
    ("textdollar", "$"),
    ("textellipsis", "…"),
    ("textemdash", "—"),
    ("textendash", "–"),
    ("texteuro", "€"),
    ("textexclamdown", "¡"),
    ("textgreater", ">"),
    ("textless", "<"),
    ("textparagraph", "¶"),
    ("textperiodcentered", "·"),
    ("textquestiondown", "¿"),
    ("textquotedblleft", "“"),
    ("textquotedblright", "”"),
    ("textquoteleft", "‘"),
    ("textquoteright", "’"),
    ("textregistered", "®"),
    ("textsection", "§"),
    ("textsterling", "£"),
    ("texttrademark", "™"),
    ("textunderscore", "_"),
    ("guillemotleft", "«"),
    ("guillemotright", "»"),
    ("guilsinglleft", "‹"),
    ("guilsinglright", "›"),
    ("quotedblbase", "„"),
    ("quotesinglbase", "‚"),
];

/// The text a symbol macro prints, when the name is one.
pub(super) fn symbol(name: &str) -> Option<&'static str> {
    SYMBOLS
        .iter()
        .find(|(symbol, _)| *symbol == name)
        .map(|(_, text)| *text)
}

/// Macros that are horizontal space and nothing else; each reads as a
/// word break. A backslash before a line end is TeX's control space.
pub(super) const SPACES: &[&str] = &[
    ",",
    ";",
    ":",
    "\n",
    "\r",
    "\t",
    "quad",
    "qquad",
    "enspace",
    "enskip",
    "thinspace",
    "space",
    "nobreakspace",
];

/// Macros that stand in for a word break even when the source has no
/// space on either side. Their arguments, if any, are layout and are
/// discarded with the command. `\nolinebreak` and `\nopagebreak` are not
/// among them: they forbid a break and print nothing.
pub(super) const WORD_SEPARATORS: &[&str] = &[
    "hspace",
    "hskip",
    "linebreak",
    "pagebreak",
    "smallskip",
    "medskip",
    "bigskip",
    "newline",
    "hfill",
    "vfill",
];

/// Macros that end a paragraph. Flattened text still needs a word break;
/// the walk also splits the surrounding run into two blocks.
pub(super) const PARAGRAPH_BREAKS: &[&str] = &["par", "newpage", "clearpage", "cleardoublepage"];

/// True when flattening `name` must leave a word break behind.
pub(super) fn is_word_separator(name: &str) -> bool {
    WORD_SEPARATORS.contains(&name) || PARAGRAPH_BREAKS.contains(&name)
}

/// True for macros that produce their own block rather than inline text.
pub(super) fn is_structural(name: &str) -> bool {
    HEADINGS.iter().any(|(heading, _)| *heading == name)
        || matches!(
            name,
            "title"
                | "author"
                | "date"
                | "caption"
                | "footnote"
                | "marginpar"
                | "includegraphics"
                | "input"
                | "include"
        )
}

/// True when the walk should flush the current paragraph at `name`.
pub(super) fn is_paragraph_break(name: &str) -> bool {
    PARAGRAPH_BREAKS.contains(&name)
}

/// Control symbols that print nothing and carry no text: the negative
/// thin space, the discretionary hyphen, the italic correction, and the
/// sentence-spacing marker.
pub(super) const INVISIBLE: &[&str] = &["!", "-", "/", "@"];

/// The control symbols that set and use tab stops inside `tabbing`, where
/// `\=`, `\'` and `` \` `` are not the accents they are everywhere else.
pub(super) const TAB_STOPS: &[char] = &['=', '>', '<', '\'', '`', '+', '-'];

/// Environments whose whole body is one display formula.
pub(super) const MATH_ENVS: &[&str] = &[
    "equation",
    "align",
    "gather",
    "multline",
    "flalign",
    "alignat",
    "displaymath",
    "eqnarray",
    "dmath",
    "dgroup",
    "darray",
    "math",
];

/// Theorem-like environments led by a labelled paragraph.
pub(super) const THEOREM_ENVS: &[&str] = &[
    "theorem",
    "lemma",
    "corollary",
    "proposition",
    "definition",
    "remark",
    "example",
    "conjecture",
];

/// Environments whose body is kept verbatim as code.
pub(super) const VERBATIM_ENVS: &[&str] = &["verbatim", "lstlisting", "minted"];

/// Table rule macros dropped inside `tabular` and in body text.
pub(super) const TABLE_RULES: &[&str] = &[
    "hline",
    "cline",
    "toprule",
    "midrule",
    "bottomrule",
    "cmidrule",
    "specialrule",
];

/// True when `name` is a table horizontal-rule macro.
pub(super) fn is_table_rule(name: &str) -> bool {
    TABLE_RULES.contains(&name)
}

/// Table color macros whose arguments are layout, not cell text.
/// `\cellcolor` takes an optional `[model]` and a `{color}`; `\rowcolor`
/// may also take two overhangs after the color. A bracket after
/// `\cellcolor` is cell text and must stay.
pub(super) const TABLE_COLORS: &[&str] = &[
    "cellcolor",
    "rowcolor",
    "rowcolors",
    "arrayrulecolor",
    "doublerulesepcolor",
];

/// True when `name` is a table color macro whose arguments are dropped.
pub(super) fn is_table_color(name: &str) -> bool {
    TABLE_COLORS.contains(&name)
}

/// Environments whose leading bracket and brace arguments set layout
/// geometry (widths, heights, languages, widths of columns) rather than
/// content. Each spec lists `'['` for an optional bracket argument and
/// `'{'` for a mandatory brace argument, consumed in order.
pub(super) const LAYOUT_ENV_SPECS: &[(&str, &str)] = &[
    ("minipage", "[[[{"),
    ("subfigure", "[[[{"),
    ("subtable", "[[[{"),
    ("wrapfigure", "[{[{"),
    ("wraptable", "[{[{"),
    ("adjustbox", "{"),
    ("adjustwidth", "{{"),
    ("multicols", "{"),
    ("multicols*", "{"),
    ("columns", "["),
    ("column", "[{"),
    ("spacing", "{"),
    ("otherlanguage", "[{"),
    ("otherlanguage*", "[{"),
    ("algorithmic", "["),
];

/// The layout argument specification for a layout wrapper environment.
pub(super) fn layout_env_spec(name: &str) -> Option<&'static str> {
    LAYOUT_ENV_SPECS
        .iter()
        .find(|(env, _)| *env == name)
        .map(|(_, spec)| *spec)
}

/// Macros that are consumed together with every bracket or brace argument
/// glued to them, and produce nothing: preamble machinery, spacing,
/// counters, page furniture. `\vspace{-1mm}` must not emit `-1mm`.
pub(super) const GREEDY_IGNORED: &[&str] = &[
    "documentclass",
    "usepackage",
    "geometry",
    "hypersetup",
    "lstset",
    "bibliography",
    "bibliographystyle",
    "newcommand",
    "renewcommand",
    "providecommand",
    "newenvironment",
    "renewenvironment",
    "newtheorem",
    "theoremstyle",
    "setlength",
    "addtolength",
    "newcounter",
    "newlength",
    "vspace",
    "hspace",
    "vskip",
    "hskip",
    "definecolor",
    "colorlet",
    "color",
    "pagestyle",
    "thispagestyle",
    "pagenumbering",
    "markboth",
    "markright",
    "lhead",
    "rhead",
    "cfoot",
    "hyphenation",
    "rule",
    "phantom",
    "hphantom",
    "vphantom",
    "linebreak",
    "nolinebreak",
    "pagebreak",
    "nopagebreak",
];

/// Bare macros silently discarded: spacing, layout, legacy formatting.
pub(super) const BARE_IGNORED: &[&str] = &[
    "noindent",
    "par",
    "smallskip",
    "medskip",
    "bigskip",
    "vfill",
    "hfill",
    "centering",
    "raggedright",
    "raggedleft",
    "maketitle",
    "tableofcontents",
    "listoffigures",
    "listoftables",
    "appendix",
    "clearpage",
    "cleardoublepage",
    "newpage",
    "protect",
    "makeatletter",
    "makeatother",
    "qed",
    "qedsymbol",
    "item",
    "newline",
    "break",
    "bf",
    "it",
    "rm",
    "sc",
    "sf",
    "sl",
    "tt",
    "cal",
    "em",
    "tiny",
    "scriptsize",
    "footnotesize",
    "small",
    "normalsize",
    "large",
    "Large",
    "LARGE",
    "huge",
    "Huge",
    "relax",
    "null",
    "strut",
    "indent",
    "ignorespaces",
    "allowbreak",
    "sloppy",
    "fussy",
    "frenchspacing",
    "nonfrenchspacing",
    "hrulefill",
    "dotfill",
];
