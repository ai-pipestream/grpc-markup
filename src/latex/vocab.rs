// SPDX-License-Identifier: Apache-2.0

//! LaTeX keyword tables, symbols, accents, and environment categories.

use std::collections::HashMap;
use std::sync::LazyLock;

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
    ("citenum", pb::ReferenceKind::Citation),
    ("parencite", pb::ReferenceKind::Citation),
    ("textcite", pb::ReferenceKind::Citation),
    ("autocite", pb::ReferenceKind::Citation),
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
    ("subref", pb::ReferenceKind::CrossRef),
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
    ("textasciigrave", "`"),
    ("textasciiacute", "´"),
    ("textquotesingle", "'"),
    ("textquotedbl", "\""),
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
    ("textyen", "¥"),
    ("textcent", "¢"),
    ("texttimes", "×"),
    ("textdiv", "÷"),
    ("textpm", "±"),
    ("pm", " ± "),
    ("textminus", "−"),
    ("textmu", "µ"),
    ("textohm", "Ω"),
    ("textonehalf", "½"),
    ("textonequarter", "¼"),
    ("textthreequarters", "¾"),
    ("textordfeminine", "ª"),
    ("textordmasculine", "º"),
    ("texttrademark", "™"),
    ("textunderscore", "_"),
    ("guillemotleft", "«"),
    ("guillemotright", "»"),
    ("guilsinglleft", "‹"),
    ("guilsinglright", "›"),
    ("quotedblbase", "„"),
    ("quotesinglbase", "‚"),
];

/// The text a symbol macro prints, when the name is one. Every macro is
/// asked, so the list is read once into a map.
pub(super) fn symbol(name: &str) -> Option<&'static str> {
    static BY_NAME: LazyLock<HashMap<&str, &str>> =
        LazyLock::new(|| SYMBOLS.iter().copied().collect());
    BY_NAME.get(name).copied()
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
        || front_matter_role(name).is_some()
        || is_picture(name)
        || matches!(
            name,
            "title"
                | "author"
                | "date"
                | "caption"
                | "captionof"
                | "footnote"
                | "footnotetext"
                | "marginpar"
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
pub(super) const VERBATIM_ENVS: &[&str] = &[
    "verbatim",
    "lstlisting",
    "minted",
    "Verbatim",
    "BVerbatim",
    "LVerbatim",
    "spverbatim",
    "boxedverbatim",
    "verbatimtab",
    "tcblisting",
    "Sinput",
    "Soutput",
    "CodeInput",
    "CodeOutput",
];

/// Table rule macros dropped inside `tabular` and in body text.
pub(super) const TABLE_RULES: &[&str] = &[
    "hline",
    "cline",
    "toprule",
    "midrule",
    "bottomrule",
    "cmidrule",
    "specialrule",
    "addlinespace",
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
    ("CJK", "{{"),
    ("CJK*", "{{"),
];

/// The layout argument specification for a layout wrapper environment.
pub(super) fn layout_env_spec(name: &str) -> Option<&'static str> {
    spec_of(LAYOUT_ENV_SPECS, name)
}

/// Macros that print nothing, each with the arguments it takes: preamble
/// machinery, spacing, counters, page furniture, index entries. `[` is an
/// optional bracket, `{` a group, `c` a control sequence or a group, `=` an
/// optional equals sign. The arguments are exact: a group or a bracket after
/// them is text, and `\vspace{1cm}{\Huge Title}` must keep its title.
pub(super) const IGNORED_SPECS: &[(&str, &str)] = &[
    ("documentclass", "[{["),
    ("documentstyle", "[{"),
    ("LoadClass", "[{["),
    ("usepackage", "[{["),
    ("RequirePackage", "[{["),
    ("PassOptionsToPackage", "{{"),
    ("PassOptionsToClass", "{{"),
    ("NeedsTeXFormat", "{["),
    ("ProvidesPackage", "{["),
    ("ProvidesClass", "{["),
    ("DeclareOption", "{{"),
    ("AtBeginDocument", "{"),
    ("AtEndDocument", "{"),
    ("geometry", "{"),
    ("hypersetup", "{"),
    ("lstset", "{"),
    ("lstdefinestyle", "{{"),
    ("lstdefinelanguage", "[{[{["),
    ("tcbset", "{"),
    ("tikzset", "{"),
    ("pgfplotsset", "{"),
    ("usetikzlibrary", "{"),
    ("usepgfplotslibrary", "{"),
    ("sisetup", "{"),
    ("DeclareSIUnit", "[c{"),
    ("captionsetup", "[{"),
    ("graphicspath", "{"),
    ("DeclareGraphicsExtensions", "{"),
    ("DeclareGraphicsRule", "{{{{"),
    ("bibliography", "{"),
    ("bibliographystyle", "{"),
    ("addbibresource", "[{"),
    ("nocite", "{"),
    ("newcommand", "c[[{"),
    ("renewcommand", "c[[{"),
    ("providecommand", "c[[{"),
    ("DeclareRobustCommand", "c[[{"),
    ("DeclareMathOperator", "c{"),
    ("DeclareMathSymbol", "c{{{"),
    ("DeclareMathAlphabet", "c{{{{"),
    ("DeclareSymbolFont", "{{{{{"),
    ("DeclareFontFamily", "{{{"),
    ("DeclareFontShape", "{{{{{{"),
    ("newenvironment", "{[[{{"),
    ("renewenvironment", "{[[{{"),
    ("newtheorem", "{[{["),
    ("theoremstyle", "{"),
    ("newtheoremstyle", "{{{{{{{{{["),
    ("numberwithin", "[{{"),
    ("crefname", "{{{"),
    ("Crefname", "{{{"),
    ("setlength", "c{"),
    ("addtolength", "c{"),
    ("settowidth", "c{"),
    ("settoheight", "c{"),
    ("newlength", "c"),
    ("newcounter", "{["),
    ("addtocounter", "{{"),
    ("stepcounter", "{"),
    ("refstepcounter", "{"),
    ("usecounter", "{"),
    ("newif", "c"),
    ("newcolumntype", "{[{"),
    ("let", "c=c"),
    ("newsavebox", "c"),
    ("sbox", "c{"),
    ("vspace", "{"),
    ("hspace", "{"),
    ("addvspace", "{"),
    ("enlargethispage", "{"),
    ("definecolor", "[{{{"),
    ("colorlet", "[{[{"),
    ("color", "[{"),
    ("pagecolor", "[{"),
    ("pagestyle", "{"),
    ("thispagestyle", "{"),
    ("pagenumbering", "{"),
    ("markboth", "{{"),
    ("markright", "{"),
    ("lhead", "[{"),
    ("chead", "[{"),
    ("rhead", "[{"),
    ("lfoot", "[{"),
    ("cfoot", "[{"),
    ("rfoot", "[{"),
    ("fancyhead", "[{"),
    ("fancyfoot", "[{"),
    ("fancyhf", "[{"),
    ("fancyheadoffset", "[{"),
    ("fancypagestyle", "{{"),
    ("titleformat", "{[{{{{["),
    ("titlespacing", "{{{{["),
    ("addcontentsline", "{{{"),
    ("addtocontents", "{{"),
    ("hyphenation", "{"),
    ("selectlanguage", "{"),
    ("inputencoding", "{"),
    ("rule", "[{{"),
    ("phantom", "{"),
    ("hphantom", "{"),
    ("vphantom", "{"),
    ("noalign", "{"),
    ("linebreak", "["),
    ("nolinebreak", "["),
    ("pagebreak", "["),
    ("nopagebreak", "["),
    ("index", "[{"),
    ("glossary", "{"),
    ("nomenclature", "[{{"),
    ("newacronym", "[{{{"),
    ("newglossaryentry", "{{"),
];

/// The arguments of a macro that prints nothing, when `name` is one.
pub(super) fn ignored_spec(name: &str) -> Option<&'static str> {
    spec_of(IGNORED_SPECS, name)
}

fn spec_of(specs: &[(&str, &'static str)], name: &str) -> Option<&'static str> {
    specs
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, spec)| *spec)
}

/// Macros that print their last argument, each with its arguments in the
/// notation of [`IGNORED_SPECS`]: those before the last are widths, heights,
/// positions, colors, languages or link targets.
pub(super) const BOX_SPECS: &[(&str, &str)] = &[
    ("makebox", "[[{"),
    ("framebox", "[[{"),
    ("fbox", "{"),
    ("parbox", "[[[{{"),
    ("raisebox", "{[[{"),
    ("resizebox", "{{{"),
    ("scalebox", "{[{"),
    ("rotatebox", "[{{"),
    ("adjustbox", "{{"),
    ("fcolorbox", "[{{{"),
    ("centerline", "{"),
    ("makecell", "[{"),
    ("thead", "[{"),
    ("shortstack", "[{"),
    ("foreignlanguage", "[{{"),
    ("hyperref", "[{"),
];

/// The arguments of a macro that prints its last one, when `name` is one.
pub(super) fn box_spec(name: &str) -> Option<&'static str> {
    spec_of(BOX_SPECS, name)
}

/// TeX parameters and primitives whose value follows without braces, as in
/// `\looseness=-1` or `\vskip 1ex plus 2pt`.
pub(super) const ASSIGNED: &[&str] = &[
    "looseness",
    "tolerance",
    "pretolerance",
    "hbadness",
    "vbadness",
    "hfuzz",
    "vfuzz",
    "overfullrule",
    "widowpenalty",
    "clubpenalty",
    "interlinepenalty",
    "hyphenpenalty",
    "exhyphenpenalty",
    "penalty",
    "emergencystretch",
    "parindent",
    "parskip",
    "baselineskip",
    "topskip",
    "leftskip",
    "rightskip",
    "abovedisplayskip",
    "belowdisplayskip",
    "abovedisplayshortskip",
    "belowdisplayshortskip",
    "tabcolsep",
    "arraycolsep",
    "arrayrulewidth",
    "fboxsep",
    "fboxrule",
    "itemsep",
    "parsep",
    "topsep",
    "leftmargin",
    "itemindent",
    "columnsep",
    "vskip",
    "hskip",
    "kern",
];

/// Front matter macros that print a block of their own, with the role the
/// block gets.
pub(super) const FRONT_MATTER: &[(&str, &str)] = &[
    ("affiliation", "affiliation"),
    ("affil", "affiliation"),
    ("address", "affiliation"),
    ("institute", "affiliation"),
    ("email", "email"),
    ("preprint", "preprint"),
];

/// The role of a front matter macro, when `name` is one.
pub(super) fn front_matter_role(name: &str) -> Option<&'static str> {
    spec_of(FRONT_MATTER, name)
}

/// Macros that show a picture file, the older ones included.
pub(super) const PICTURES: &[&str] = &["includegraphics", "epsfig", "psfig", "epsfbox", "epsffile"];

/// True when `name` shows a picture file.
pub(super) fn is_picture(name: &str) -> bool {
    PICTURES.contains(&name)
}

/// Macros whose argument is a key, a path or a file name: dashes, quotes
/// and `&` in it are part of the name.
pub(super) fn takes_a_name(name: &str) -> bool {
    citation_kind(name).is_some()
        || is_picture(name)
        || matches!(name, "label" | "bibitem" | "input" | "include")
}

/// Macros that print an address, a number or code: dashes, quotes and `&` in
/// it are printed as they are.
pub(super) const LITERAL_ARGS: &[&str] = &[
    "nolinkurl",
    "path",
    "doi",
    "detokenize",
    "code",
    "mintinline",
];

/// What a float holds first and foremost, which is what its caption names.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FloatKind {
    /// A figure, or an environment of no stated kind.
    Figure,
    /// A table.
    Table,
}

impl FloatKind {
    pub(super) const fn other(self) -> Self {
        match self {
            Self::Figure => Self::Table,
            Self::Table => Self::Figure,
        }
    }

    /// The role of a caption of this kind that nothing on the page took.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Figure => "figure",
            Self::Table => "table",
        }
    }
}

/// How an environment that can hold a `\caption` stands to a float.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FloatScope {
    /// A float of its own.
    Whole,
    /// A numbered part of one: its caption reads `(a) ...`.
    Part,
    /// A piece of the page, and a float only when it holds a caption or
    /// stands in one beside other pieces.
    Box,
    /// Alignment: what it holds stands where the environment stands.
    Aligned,
}

/// Environments whose `\caption` belongs to the picture or table in them.
pub(super) const FLOAT_ENVS: &[(&str, FloatKind, FloatScope)] = &[
    ("figure", FloatKind::Figure, FloatScope::Whole),
    ("wrapfigure", FloatKind::Figure, FloatScope::Whole),
    ("floatingfigure", FloatKind::Figure, FloatScope::Whole),
    ("sidewaysfigure", FloatKind::Figure, FloatScope::Whole),
    ("SCfigure", FloatKind::Figure, FloatScope::Whole),
    ("subfigure", FloatKind::Figure, FloatScope::Part),
    ("table", FloatKind::Table, FloatScope::Whole),
    ("wraptable", FloatKind::Table, FloatScope::Whole),
    ("sidewaystable", FloatKind::Table, FloatScope::Whole),
    ("threeparttable", FloatKind::Table, FloatScope::Whole),
    ("subtable", FloatKind::Table, FloatScope::Part),
    ("minipage", FloatKind::Figure, FloatScope::Box),
    ("center", FloatKind::Figure, FloatScope::Aligned),
];

/// The kind and the scope of a float environment.
pub(super) fn float_env(base: &str) -> Option<(FloatKind, FloatScope)> {
    FLOAT_ENVS
        .iter()
        .find(|(name, ..)| *name == base)
        .map(|(_, kind, scope)| (*kind, *scope))
}

/// Macros that set a part of a float with its own caption:
/// `\subfloat[caption]{content}`.
pub(super) const SUB_FLOATS: &[&str] = &["subfloat", "subfigure", "subtable", "subcaptionbox"];

/// Environments whose body is rows of cells.
pub(super) const TABULAR_ENVS: &[&str] = &[
    "tabular",
    "tabularx",
    "tabulary",
    "longtable",
    "supertabular",
    "xltabular",
];

/// Row ends, and the marks of a table's repeated head and foot.
pub(super) const LONGTABLE_MARKS: &[&str] = &["endhead", "endfirsthead", "endfoot", "endlastfoot"];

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
