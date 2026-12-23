// SPDX-License-Identifier: Apache-2.0

use crate::parse::Cancel;
use crate::spans::Inline;

use super::flatten::{clean_math, flatten_into};
use super::macros::CustomMacro;
use super::shows::Shows;
use super::table::column_specs;
use super::*;

fn flat(latex: &str) -> String {
    let nodes = Parser::new(latex).nodes(None);
    flatten_nodes(&nodes, &Macros::default())
}

#[test]
fn inline_commands_flatten_to_their_text() {
    assert_eq!(flat("\\textbf{bold} and \\emph{em}"), "bold and em");
    assert_eq!(
        flat("A\\footnote{kept} B"),
        "A1 B",
        "the marker stays in the text"
    );
    assert_eq!(flat("x~y"), "x y");
    assert_eq!(flat("50\\% \\& \\$5"), "50% & $5");
}

#[test]
fn accent_macros_compose_the_accented_letter() {
    assert_eq!(flat("Kurt G\\\"odel"), "Kurt Gödel");
    assert_eq!(flat("Fran\\c{c}ois Caf\\'e"), "François Café");
    assert_eq!(flat("Fran\\c cois"), "François");
    assert_eq!(flat("\\`a \\^{o} \\~n \\=a \\.z"), "à ô ñ ā ż");
    assert_eq!(
        flat("\\v{s} \\u{g} \\H{o} \\k{a} \\r{a} \\d{o}"),
        "š ğ ő ą å ọ"
    );
    assert_eq!(flat("{\\\"u}ber \\\"Uber \\'Etat"), "über Über État");
    // Two accents stack, innermost first.
    assert_eq!(flat("\\'{\\^a}"), "ấ");
    // No precomposed letter exists: the base keeps its combining mark.
    assert_eq!(flat("\\b{o}"), "o\u{331}");
    assert_eq!(flat("\\t{oo}"), "o\u{361}o");
}

#[test]
fn accents_take_the_dotless_letters_as_their_base() {
    assert_eq!(flat("na\\\"{\\i}ve \\'{\\i} \\^\\j"), "naïve í ĵ");
    // Below the letter the dot stays where it was.
    assert_eq!(flat("\\d{\\i}"), "ı\u{323}");
    assert_eq!(flat("\\i\\ and \\j"), "ı and ȷ");
}

#[test]
fn an_accent_over_nothing_is_the_accent_character() {
    assert_eq!(flat("a\\~{}b x\\^{}2"), "a~b x^2");
    assert_eq!(flat("\\c{}"), "¸");
}

#[test]
fn symbol_macros_map_to_their_characters() {
    // TeX swallows the blanks after a control word.
    assert_eq!(flat("stra\\ss e"), "straße");
    assert_eq!(
        flat("\\AA ngstr\\\"om, S\\o ren, \\L\\'od\\'z"),
        "Ångström, Søren, Łódź"
    );
    assert_eq!(
        flat("\\oe uvre \\ae on, \\S 4, \\copyright\\ 2024, \\pounds 5"),
        "œuvre æon, §4, © 2024, £5"
    );
    assert_eq!(
        flat("wait\\ldots{} \\LaTeX{} and \\TeX"),
        "wait… LaTeX and TeX"
    );
    assert_eq!(
        flat("pages 3\\textendash 5\\textemdash see 5\\,km"),
        "pages 3–5—see 5 km"
    );
    assert_eq!(flat("re\\-flow it\\/ now"), "reflow it now");
}

#[test]
fn a_symbol_macro_does_not_swallow_a_paragraph_break() {
    let nodes = Parser::new("stra\\ss\n\nnext").nodes(None);
    assert!(
        matches!(nodes.last(), Some(Node::Text(text)) if text.starts_with("\n\n")),
        "{nodes:?}"
    );
    assert_eq!(flat("stra\\ss\n  e"), "straße");
}

#[test]
fn tab_stops_in_a_tabbing_environment_are_not_accents() {
    assert_eq!(
        flat("\\begin{tabbing}Name\\=Value\\\\ A\\>B\\'C\\end{tabbing} \\=a"),
        "Name Value A B C ā"
    );
}

#[test]
fn a_user_definition_wins_over_a_built_in_symbol() {
    let mut defs = HashMap::new();
    defs.insert(
        "S".to_owned(),
        CustomMacro {
            num_args: 0,
            opt_default: None,
            body: "Symmetric".to_owned(),
            shows: Shows::default(),
        },
    );
    let macros = Macros::with_opaque(defs, HashSet::new(), 64);
    let nodes = Parser::new("the \\S{} group").nodes(None);
    assert_eq!(flatten_nodes(&nodes, &macros), "the Symmetric group");
}

#[test]
fn a_redefined_accent_letter_shadows_the_kernel_macro() {
    let source = "\\newcommand{\\v}[1]{\\mathbf{#1}} \\def\\d{d} \\def\\c#1{#1}";
    let mut defs = HashMap::new();
    let mut opaque = HashSet::new();
    collect_newcommands(source, &mut defs, &mut opaque);
    assert!(opaque.contains("c"), "delimited \\def stays opaque");
    let macros = Macros::with_opaque(defs.clone(), opaque, source.len());
    let nodes = Parser::with_custom(
        "the vector \\v{x} over \\d t and \\c{z}",
        Cancel::default(),
        &defs,
    )
    .nodes(None);
    assert_eq!(
        flatten_nodes(&nodes, &macros),
        "the vector x over d t and z"
    );
    let unmapped = macros.unmapped.borrow();
    assert_eq!(unmapped.names.get("c"), Some(&1));
    assert!(!unmapped.names.contains_key("v"));
    assert!(!unmapped.names.contains_key("d"));
}

#[test]
fn a_definition_that_uses_itself_under_an_accent_expands_once() {
    let source = "\\newcommand{\\loop}{x\\'{\\loop}}";
    let mut defs = HashMap::new();
    collect_newcommands(source, &mut defs, &mut HashSet::new());
    let macros = Macros::with_opaque(defs, HashSet::new(), 1 << 20);
    let nodes = Parser::new("\\loop").nodes(None);
    // The inner use is not expanded again, so the accent has no base.
    assert_eq!(flatten_nodes(&nodes, &macros), "x´");
}

#[test]
fn unmapped_macros_are_counted_by_name() {
    let macros = Macros::default();
    let nodes = Parser::new("A\\foo{} B\\foo{} C\\baz{x} G\\\"odel \\noindent").nodes(None);
    assert_eq!(flatten_nodes(&nodes, &macros), "A B Cx Gödel");
    let unmapped = macros.unmapped.borrow();
    assert_eq!(unmapped.names.get("foo"), Some(&2));
    assert_eq!(unmapped.names.get("baz"), Some(&1));
    assert_eq!(unmapped.names.len(), 2, "{:?}", unmapped.names);
}

#[test]
fn unmapped_macro_names_are_bounded() {
    let macros = Macros::default();
    let source: String = (0..200).map(|n| format!("\\m{} ", letters(n))).collect();
    let nodes = Parser::new(&source).nodes(None);
    let _ = flatten_nodes(&nodes, &macros);
    let unmapped = macros.unmapped.borrow();
    assert_eq!(unmapped.names.len(), MAX_UNMAPPED_NAMES);
    assert_eq!(unmapped.others, 200 - MAX_UNMAPPED_NAMES as u64);
}

#[test]
fn an_overlong_unmapped_name_is_counted_but_not_printed() {
    let macros = Macros::default();
    let source = format!("\\{} x", "a".repeat(MAX_UNMAPPED_NAME_LEN + 1));
    let nodes = Parser::new(&source).nodes(None);
    assert_eq!(flatten_nodes(&nodes, &macros), "x");
    let unmapped = macros.unmapped.borrow();
    assert!(unmapped.names.is_empty());
    assert_eq!(unmapped.others, 1);
}

/// A distinct all-letter suffix for `n`, since macro names take no digits.
fn letters(mut n: usize) -> String {
    let mut out = String::new();
    loop {
        out.push(char::from(b'a' + u8::try_from(n % 26).expect("under 26")));
        n /= 26;
        if n == 0 {
            return out;
        }
    }
}

/// The text and the runs a snippet flattens to.
fn runs(latex: &str) -> (String, Vec<pb::InlineSpan>) {
    let nodes = Parser::new(latex).nodes(None);
    let mut out = Inline::default();
    flatten_into(&nodes, &Macros::default(), 0, &mut out);
    out.take()
}

/// The text one run covers, sliced by code points.
fn covered(text: &str, span: &pb::InlineSpan) -> String {
    let range = span.range.expect("a run has a range");
    text.chars()
        .skip(range.start as usize)
        .take((range.end - range.start) as usize)
        .collect()
}

#[test]
fn citations_and_refs_keep_their_keys_and_their_kind() {
    let (text, spans) = runs("see \\cite{knuth84}");
    assert_eq!(text, "see knuth84", "no bracketed placeholder");
    assert_eq!(covered(&text, &spans[0]), "knuth84");
    assert_eq!(spans[0].reference.as_deref(), Some("knuth84"));
    assert_eq!(spans[0].reference_kind, pb::ReferenceKind::Citation as i32);

    let (text, spans) = runs("Fig.~\\ref{fig:a}");
    assert_eq!(text, "Fig. fig:a");
    assert_eq!(
        spans[0].reference_kind,
        pb::ReferenceKind::CrossRef as i32,
        "a cross reference is not a citation"
    );

    let (text, spans) = runs("\\eqref{eq:mass}");
    assert_eq!(text, "eq:mass");
    assert_eq!(
        spans[0].reference_kind,
        pb::ReferenceKind::EquationRef as i32
    );

    let (text, spans) = runs("page \\pageref{sec:m} and \\cref{sec:m}");
    assert_eq!(text, "page sec:m and sec:m");
    assert_eq!(spans[0].reference.as_deref(), Some("sec:m"));
    assert_eq!(spans[0].reference_kind, pb::ReferenceKind::CrossRef as i32);
    assert_eq!(spans[1].reference_kind, pb::ReferenceKind::CrossRef as i32);

    let (text, spans) = runs("\\citealt{knuth84} \\citealp{knuth84}");
    assert_eq!(text, "knuth84 knuth84");
    assert_eq!(spans[0].reference_kind, pb::ReferenceKind::Citation as i32);
    assert_eq!(spans[1].reference_kind, pb::ReferenceKind::Citation as i32);

    // One macro, two works.
    let (text, spans) = runs("\\cite{a,b}");
    assert_eq!(text, "a, b");
    assert_eq!(spans.len(), 2);
    assert_eq!(covered(&text, &spans[1]), "b");
}

#[test]
fn href_and_url_leave_a_link_run_not_punctuation() {
    let (text, spans) = runs("\\href{https://example.com}{Docs}");
    assert_eq!(text, "Docs", "the URL is not smuggled into the prose");
    assert_eq!(covered(&text, &spans[0]), "Docs");
    assert_eq!(spans[0].hyperlink.as_deref(), Some("https://example.com"));

    let (text, spans) = runs("\\url{https://example.com}");
    assert_eq!(text, "https://example.com");
    assert_eq!(spans[0].hyperlink.as_deref(), Some("https://example.com"));
}

#[test]
fn text_wrappers_name_the_run_they_cover() {
    let (text, spans) = runs("\\textbf{bold} et \\emph{prêt} et \\texttt{code}");
    assert_eq!(text, "bold et prêt et code");
    let seen: Vec<(String, Vec<i32>)> = spans
        .iter()
        .map(|span| (covered(&text, span), span.styles.clone()))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("bold".to_owned(), vec![pb::SpanStyle::Bold as i32]),
            ("prêt".to_owned(), vec![pb::SpanStyle::Italic as i32]),
            ("code".to_owned(), vec![pb::SpanStyle::Code as i32]),
        ],
        "the accented run's range is in code points"
    );
}

#[test]
fn a_column_specification_is_geometry_rather_than_something_to_skip() {
    let nodes = Parser::new("{|l|c|r|}").nodes(None);
    let Some(Node::Group(spec)) = nodes.first() else {
        panic!("one group, got {nodes:?}");
    };
    assert_eq!(
        column_specs(spec, &Macros::default())
            .iter()
            .map(|column| column.align)
            .collect::<Vec<_>>(),
        vec![
            pb::Alignment::Left as i32,
            pb::Alignment::Center as i32,
            pb::Alignment::Right as i32,
        ]
    );

    let nodes = Parser::new("{l p{5cm}}").nodes(None);
    let Some(Node::Group(spec)) = nodes.first() else {
        panic!("one group");
    };
    let columns = column_specs(spec, &Macros::default());
    assert_eq!(columns.len(), 2);
    assert_eq!(columns[1].align, pb::Alignment::Justify as i32);
    assert_eq!(columns[1].width.as_deref(), Some("5cm"));
}

#[test]
fn comments_strip_but_escaped_percent_survives() {
    assert_eq!(flat("kept % dropped\nline"), "kept line");
    assert_eq!(flat("100\\% sure"), "100% sure");
}

#[test]
fn spacing_macros_take_their_arguments_with_them() {
    assert_eq!(flat("a\\vspace{-1mm} b"), "a b");
    assert_eq!(flat("\\usepackage[utf8]{inputenc}x"), "x");
    assert_eq!(flat("one\\hspace{1em}two"), "one two");
    assert_eq!(flat("one\\linebreak two"), "one two");
    assert_eq!(flat("one\\par two"), "one two");
}

#[test]
fn custom_newcommands_and_defs_expand_with_parameters_and_defaults() {
    let mut defs = HashMap::new();
    let mut opaque = HashSet::new();
    collect_newcommands(
        "\\newcommand{\\etal}{et al.}\\newcommand{\\pair}[2]{#1-#2}\\newcommand{\\greet}[2][Hello]{#1, #2!}\\def\\gap{\\hfill\\medskip}",
        &mut defs,
        &mut opaque,
    );
    assert_eq!(defs.get("etal").map(|m| m.body.as_str()), Some("et al."));
    assert_eq!(defs.get("pair").map(|m| m.num_args), Some(2));
    assert_eq!(
        defs.get("greet").and_then(|m| m.opt_default.as_deref()),
        Some("Hello")
    );
    assert!(opaque.is_empty());

    let macros = Macros::with_opaque(defs.clone(), opaque, 1024);
    let nodes = Parser::with_custom(
        "Knuth \\etal shipped \\pair{A}{B}. \\greet{Ada} \\greet[Hi]{World} \\gap",
        Cancel::default(),
        &defs,
    )
    .nodes(None);
    assert_eq!(
        flatten_nodes(&nodes, &macros),
        "Knuth et al. shipped A-B. Hello, Ada! Hi, World!"
    );
}

#[test]
fn citations_with_notes_and_rule_arguments_parse_cleanly() {
    let (text, spans) =
        runs("See \\cite[p.~42]{knuth84} and \\citep[see][chap.~2]{a,b} or \\citet[cf.][]{x}.");
    assert_eq!(text, "See knuth84, p. 42 and see a, b, chap. 2 or cf. x.");
    let refs: Vec<(&str, &str)> = spans
        .iter()
        .map(|s| (s.reference.as_deref().unwrap_or(""), ""))
        .collect();
    assert_eq!(refs.len(), 4);
    assert_eq!(covered(&text, &spans[0]), "knuth84");
    assert_eq!(covered(&text, &spans[1]), "a");
    assert_eq!(covered(&text, &spans[2]), "b");
    assert_eq!(covered(&text, &spans[3]), "x");

    assert_eq!(
        flat(
            "before\\cmidrule[0.5pt](lr){1-2}\\toprule[1pt]\\specialrule{1pt}{2pt}{2pt}\\hline after"
        ),
        "before after"
    );
}

#[test]
fn math_cleaning_lifts_the_label_out_instead_of_deleting_it() {
    let (text, label) = clean_math("  E = mc^2 \\label{eq:emc}  ", &Macros::default());
    assert_eq!(text, "E = mc^2");
    assert_eq!(
        label.as_deref(),
        Some("eq:emc"),
        "the anchor every eqref points at"
    );
    let (text, label) = clean_math("a\\label{x}b", &Macros::default());
    assert_eq!(text, "ab");
    assert_eq!(label.as_deref(), Some("x"));
}

#[test]
fn the_document_environment_is_found_wherever_it_sits() {
    let nodes = Parser::new("preamble \\begin{document}body\\end{document}").nodes(None);
    let body = find_document(&nodes).expect("found");
    assert_eq!(flatten_nodes(body, &Macros::default()), "body");
    assert!(find_document(&Parser::new("no env").nodes(None)).is_none());
}

#[test]
fn preamble_metadata_is_scanned_before_the_body() {
    let nodes = Parser::new(
            "\\title{The Title}\\author{Ada}\\date{1843}\\begin{document}\\title{Ignored}\\end{document}",
        )
        .nodes(None);
    let (mut title, mut authors, mut date) = (None, Vec::new(), None);
    scan_metadata(
        &nodes,
        &Macros::default(),
        &mut title,
        &mut authors,
        &mut date,
    );
    assert_eq!(title.as_deref(), Some("The Title"));
    assert_eq!(authors.len(), 1);
    assert_eq!(authors[0].0, "author");
    assert_eq!(flatten_nodes(authors[0].2, &Macros::default()), "Ada");
    assert_eq!(date.as_deref(), Some("1843"));
}

#[test]
fn verbatim_bodies_are_captured_raw() {
    let nodes =
        Parser::new("\\begin{verbatim}\\textbf{not parsed} & $x$\n\\end{verbatim}").nodes(None);
    let Some(Node::Environment { name, raw, .. }) = nodes.first() else {
        panic!("one environment, got {nodes:?}");
    };
    assert_eq!(name, "verbatim");
    assert_eq!(raw.trim(), "\\textbf{not parsed} & $x$");
}
