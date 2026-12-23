// SPDX-License-Identifier: Apache-2.0

//! LaTeX macros the document redefines, and labels, counters and arguments
//! read over comments and blank lines.

mod common;

use common::latex::paragraphs;
use common::{
    blocks_labelled, client, document, options, parse_ok, spanned, table_rows, table_starts, texts,
};
use grpc_markup::document_fold::integrity_errors;
use grpc_markup::proto::v1 as pb;

/// Labels before and after what they name, and references to both.
const ANCHORED: &str = r"\documentclass{article}
\begin{document}
\section{Method}\label{sec:method}

See \ref{sec:method} and \eqref{eq:mass}, and the
\href{https://example.com}{project page}\footnote{Hosted elsewhere.}.

\begin{equation}\label{eq:mass}
E = mc^2
\end{equation}
\end{document}
";

fn with_document() -> pb::ParseOptions {
    pb::ParseOptions {
        emit_document: true,
        ..options(pb::MarkupFormat::Latex)
    }
}

fn assert_fold_ok(events: &[pb::ParseMarkupResponse]) {
    let folded = document(events).expect("the fold was requested");
    assert_eq!(integrity_errors(folded), Vec::<String>::new());
}

#[tokio::test]
async fn labels_become_anchors_and_references_point_at_them() {
    let client = client().await;
    let events = parse_ok(&client, ANCHORED, options(pb::MarkupFormat::Latex)).await;
    let headers = blocks_labelled(&events, pb::BlockLabel::SectionHeader);
    let method = headers
        .iter()
        .find(|header| header.text == "Method")
        .expect("the labelled section");
    assert_eq!(
        method.anchor_id.as_deref(),
        Some("sec:method"),
        "a label following a sectioning command anchors it"
    );

    let formulas = blocks_labelled(&events, pb::BlockLabel::Formula);
    assert_eq!(
        texts(&formulas),
        ["\\begin{equation}\nE = mc^2\n\\end{equation}"]
    );
    assert_eq!(
        formulas[0].anchor_id.as_deref(),
        Some("eq:mass"),
        "the label the cleaning used to delete"
    );

    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    let referring = paragraphs
        .iter()
        .find(|block| block.text.starts_with("See "))
        .expect("the referring paragraph");
    let kinds: Vec<(String, i32)> = referring
        .spans
        .iter()
        .filter(|span| {
            span.reference.is_some() && span.reference_kind != pb::ReferenceKind::Footnote as i32
        })
        .map(|span| (spanned(&referring.text, span), span.reference_kind))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("sec:method".to_owned(), pb::ReferenceKind::CrossRef as i32),
            ("eq:mass".to_owned(), pb::ReferenceKind::EquationRef as i32),
        ]
    );
    assert!(
        referring
            .spans
            .iter()
            .any(|span| span.hyperlink.as_deref() == Some("https://example.com")),
        "the href is a run, not a bracketed string"
    );
}

#[tokio::test]
async fn a_redefined_label_still_anchors_and_a_redefined_rule_drops_its_option() {
    let client = client().await;
    for definition in [
        r"\renewcommand{\label}[1]{\oldlabel{#1}}",
        r"\renewcommand{\label}[2][]{\oldlabel{#2}}",
        r"\renewcommand{\label}{\oldlabel}",
    ] {
        let latex = format!(
            r"\documentclass{{article}}
{definition}
\renewcommand{{\toprule}}{{\oldtoprule}}
\renewcommand{{\cmidrule}}{{\oldcmidrule}}
\renewcommand{{\hline}}[1]{{\noalign{{\hrule height #1}}}}
\begin{{document}}
\section{{Intro}}\label{{sec:i}}

Words \label{{p:1}} here.

\begin{{table}}
\label{{tab:t}}
\begin{{tabular}}{{l}}
\toprule[2pt]
a \\
\cmidrule(lr){{1-1}}
b \\
\hline{{3pt}}
c \\
\end{{tabular}}
\end{{table}}
\end{{document}}
"
        );
        let events = parse_ok(&client, &latex, with_document()).await;
        assert_fold_ok(&events);
        let headers = blocks_labelled(&events, pb::BlockLabel::SectionHeader);
        assert_eq!(texts(&headers), ["Intro"], "{definition}");
        assert_eq!(
            headers[0].anchor_id.as_deref(),
            Some("sec:i"),
            "{definition}"
        );
        let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
        assert_eq!(texts(&paragraphs), ["Words here."], "{definition}");
        assert_eq!(paragraphs[0].anchor_id.as_deref(), Some("p:1"));
        assert_eq!(
            table_starts(&events)[0].anchor_id.as_deref(),
            Some("tab:t"),
            "{definition}"
        );
        let cells: Vec<String> = table_rows(&events)
            .iter()
            .map(|row| row.cells[0].text.clone())
            .collect();
        assert_eq!(cells, ["a", "b", "c"], "{definition}");
    }
}

#[tokio::test]
async fn enumerate_resumes_a_named_series() {
    let latex = r"\begin{document}
\begin{enumerate}[series=steps]
\item one
\item two
\end{enumerate}
\begin{enumerate}[label=(\alph*), series={other}]
\item a
\end{enumerate}
\begin{enumerate}[resume=steps]
\item three
\item four
\end{enumerate}
\begin{enumerate}[resume*={other}]
\item b
\end{enumerate}
\begin{enumerate}[resume = steps]
\item five
\end{enumerate}
\begin{enumerate}[resume=unknown]
\item fresh
\end{enumerate}
\begin{enumerate}[resume=steps, start=9]
\item nine
\end{enumerate}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let items: Vec<(String, Option<String>)> = blocks_labelled(&events, pb::BlockLabel::ListItem)
        .iter()
        .map(|item| (item.text.clone(), item.marker.clone()))
        .collect();
    let expected = [
        ("one", None),
        ("two", None),
        ("a", None),
        ("three", Some("3.")),
        ("four", Some("4.")),
        ("b", Some("2.")),
        ("five", Some("5.")),
        ("fresh", None),
        ("nine", Some("9.")),
    ]
    .map(|(text, marker)| (text.to_owned(), marker.map(str::to_owned)));
    assert_eq!(items, expected);
}

#[tokio::test]
async fn several_comment_lines_before_a_layout_argument_do_not_leak_it() {
    let latex = r"\begin{document}
a \setcounter{page} % first
% second
  % third
{4} b \setcounter % one
{page}
% two
{5} c

\begin{tabular}{l}
\cellcolor % first
% second
[HTML] % third
% fourth
{FF0000}x \\
\rowcolor % first
% second
{red}y \\
\end{tabular}

d \setcounter{page} % a blank line ends the call

{kept}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        ["a b c", "d", "kept"]
    );
    let cells: Vec<String> = table_rows(&events)
        .iter()
        .map(|row| row.cells[0].text.clone())
        .collect();
    assert_eq!(cells, ["x", "y"]);
}

#[tokio::test]
async fn capitalised_reference_macros_keep_their_keys() {
    let client = client().await;
    for (command, kind) in [
        ("Citeyearpar", pb::ReferenceKind::Citation),
        ("Ref", pb::ReferenceKind::CrossRef),
        ("Vref", pb::ReferenceKind::CrossRef),
        ("Nameref", pb::ReferenceKind::CrossRef),
    ] {
        let latex = format!("\\begin{{document}}\nSee \\{command}{{k}}.\n\\end{{document}}\n");
        let events = parse_ok(&client, &latex, with_document()).await;
        assert_fold_ok(&events);
        let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
        assert_eq!(texts(&paragraphs), ["See k."], "\\{command}");
        let references: Vec<(Option<&str>, i32)> = paragraphs[0]
            .spans
            .iter()
            .map(|span| (span.reference.as_deref(), span.reference_kind))
            .collect();
        assert_eq!(references, [(Some("k"), kind as i32)], "\\{command}");
    }
}

#[tokio::test]
async fn a_proof_note_that_ends_in_punctuation_gets_no_second_stop() {
    let client = client().await;
    for (environment, note, expected) in [
        ("theorem", "Goldbach", "Theorem (Goldbach)."),
        ("theorem", "Smith et al.", "Theorem (Smith et al.)."),
        ("theorem", "Why?", "Theorem (Why?)."),
        ("proof", "Sketch", "Sketch."),
        ("proof", "Sketch.", "Sketch."),
        ("proof", "Why?", "Why?"),
        ("proof", "Done!", "Done!"),
        ("proof", "Case 1:", "Case 1:"),
        ("proof", "``Why?''", "“Why?”"),
        ("proof", "Lemma (a)", "Lemma (a)."),
    ] {
        let latex = format!(
            "\\begin{{document}}\n\\begin{{{environment}}}[{note}]Body\\end{{{environment}}}\n\\end{{document}}\n"
        );
        let events = parse_ok(&client, &latex, with_document()).await;
        assert_fold_ok(&events);
        assert_eq!(
            texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
            [expected, "Body"],
            "[{note}]"
        );
    }
}

#[tokio::test]
async fn a_label_redefined_with_a_default_still_anchors() {
    let client = client().await;
    for parameters in ["[0][x]", "[1][x]"] {
        let latex = format!(
            r"\newcommand{{\label}}{parameters}{{}}
\begin{{document}}
\section{{One}}\label{{sec:one}}

Text.
\end{{document}}
"
        );
        let events = parse_ok(&client, &latex, with_document()).await;
        assert_fold_ok(&events);
        let headers = blocks_labelled(&events, pb::BlockLabel::SectionHeader);
        assert_eq!(texts(&headers), ["One"], "{parameters}");
        assert_eq!(headers[0].anchor_id.as_deref(), Some("sec:one"));
        let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
        assert_eq!(texts(&paragraphs), ["Text."], "{parameters}");
    }
}

#[tokio::test]
async fn a_blank_line_with_no_text_before_it_keeps_the_label() {
    let latex = r"\begin{document}
\label{p:1}

Hello

Next \label{p:2}

Last
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let anchors: Vec<(String, Option<String>)> =
        blocks_labelled(&events, pb::BlockLabel::Paragraph)
            .iter()
            .map(|block| (block.text.clone(), block.anchor_id.clone()))
            .collect();
    let expected = [
        ("Hello", Some("p:1")),
        ("Next", Some("p:2")),
        ("Last", None),
    ]
    .map(|(text, anchor)| (text.to_owned(), anchor.map(str::to_owned)));
    assert_eq!(anchors, expected);
}

#[tokio::test]
async fn typewriter_text_from_a_macro_keeps_its_dashes() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\newcommand{\\flag}{--verbose}\\begin{document}Use \\texttt{\\flag} -- or \\flag.\\end{document}",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(paragraphs(&events), ["Use --verbose – or –verbose."]);
}
