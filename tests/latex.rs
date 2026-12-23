// SPDX-License-Identifier: Apache-2.0

//! Golden mapping tests for the LaTeX fold, over a real socket.

mod common;

use common::{
    blocks_labelled, client, document, images, info, options, parse, parse_ok, sniff_options,
    spanned, status, styles, table_rows, table_starts, texts, warning,
};
use grpc_markup::document::v1 as doc;
use grpc_markup::document_fold::integrity_errors;
use grpc_markup::proto::v1 as pb;

/// A document exercising the preamble (skipped machinery, surfaced
/// metadata, a custom macro), the section ladder, inline flattening,
/// citations, lists, a tabular with spans and rules, verbatim code,
/// display and inline math, a figure, a quote and an unknown environment.
const LATEX: &str = r#"\documentclass[11pt]{article}
\usepackage[utf8]{inputenc}
\newcommand{\engine}{Analytical Engine}
\title{Streaming Markup}
\author{Ada Lovelace}
\date{1843}

\begin{document}
\maketitle

\begin{abstract}
Programs are woven like brocade.
\end{abstract}

\section{Introduction}

An opening paragraph with \textbf{bold} and \emph{emphasis},
citing \cite{menabrea1843} about the \engine.

It even has $x^2$ inline math.

\subsection{Detail}

\begin{itemize}
  \item first bullet
  \item second bullet
  \begin{enumerate}
    \item nested one
  \end{enumerate}
\end{itemize}

\begin{quote}
A quoted sentence.
\end{quote}

\begin{tabular}{|l|c|}
\hline
Name & Role \\
\hline
Ada & \multicolumn{2}{c}{Analyst and lead} \\
\hline
\end{tabular}

\begin{verbatim}
fn main() {
    println!("hi");
}
\end{verbatim}

\begin{equation}
E = mc^2 \label{eq:emc}
\end{equation}

\begin{figure}
\includegraphics[width=\textwidth]{figures/engine.png}
\caption{The engine}
\end{figure}

\begin{mysteryenv}
Text inside an unknown environment survives.
\end{mysteryenv}

\end{document}
"#;

#[tokio::test]
async fn preamble_metadata_surfaces_and_machinery_does_not() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    let info = info(&events);
    assert_eq!(info.format, pb::MarkupFormat::Latex as i32);
    assert_eq!(info.title.as_deref(), Some("Streaming Markup"));

    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Title)),
        ["Streaming Markup"]
    );
    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    let author = paragraphs
        .iter()
        .find(|p| p.role == "author")
        .expect("the author paragraph");
    assert_eq!(author.text, "Ada Lovelace");
    let date = paragraphs
        .iter()
        .find(|p| p.role == "date")
        .expect("the date paragraph");
    assert_eq!(date.text, "1843");

    for block in common::text_blocks(&events) {
        assert!(!block.text.contains("documentclass"), "{}", block.text);
        assert!(!block.text.contains("usepackage"), "{}", block.text);
        assert!(!block.text.contains("11pt"), "preamble options leaked");
    }
}

#[tokio::test]
async fn the_section_ladder_uses_doclings_levels() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    let headers = blocks_labelled(&events, pb::BlockLabel::SectionHeader);
    let names: Vec<(String, Option<u32>)> =
        headers.iter().map(|h| (h.text.clone(), h.level)).collect();
    assert!(names.contains(&("Abstract".to_owned(), Some(1))));
    assert!(names.contains(&("Introduction".to_owned(), Some(1))));
    assert!(names.contains(&("Detail".to_owned(), Some(2))));
    let abstract_header = headers.iter().find(|h| h.text == "Abstract").unwrap();
    assert_eq!(abstract_header.role, "abstract");
}

#[tokio::test]
async fn inline_commands_flatten_and_custom_macros_expand() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    let opening = paragraphs
        .iter()
        .find(|p| p.text.starts_with("An opening paragraph"))
        .unwrap_or_else(|| panic!("{:?}", texts(&paragraphs)));
    assert_eq!(
        opening.text,
        "An opening paragraph with bold and emphasis, citing menabrea1843 about the \
         Analytical Engine."
    );
    let styled: Vec<(String, Vec<pb::SpanStyle>)> = opening
        .spans
        .iter()
        .filter(|span| !span.styles.is_empty())
        .map(|span| (spanned(&opening.text, span), styles(span)))
        .collect();
    assert_eq!(
        styled,
        vec![
            ("bold".to_owned(), vec![pb::SpanStyle::Bold]),
            ("emphasis".to_owned(), vec![pb::SpanStyle::Italic]),
        ],
        "the macro name is an exact styling signal and now reaches the wire"
    );
    let citation = opening
        .spans
        .iter()
        .find(|span| span.reference_kind == pb::ReferenceKind::Citation as i32)
        .expect("a citation run");
    assert_eq!(citation.reference.as_deref(), Some("menabrea1843"));
    assert_eq!(spanned(&opening.text, citation), "menabrea1843");

    let math = paragraphs
        .iter()
        .find(|p| p.text.starts_with("It even has"))
        .expect("the math paragraph");
    assert_eq!(math.text, "It even has x^2 inline math.");
    let run = math
        .spans
        .iter()
        .find(|span| styles(span).contains(&pb::SpanStyle::Math))
        .expect("an inline math run");
    assert_eq!(run.raw.as_deref(), Some("x^2"));
}

#[tokio::test]
async fn lists_nest_and_enumerate_is_enumerated() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    let items = blocks_labelled(&events, pb::BlockLabel::ListItem);
    assert_eq!(
        texts(&items),
        ["first bullet", "second bullet", "nested one"]
    );
    assert_eq!(items[0].list_depth, Some(1));
    assert!(!items[0].enumerated);
    assert!(items[0].marker.is_none(), "LaTeX numbering is implicit");
    assert_eq!(items[2].list_depth, Some(2));
    assert!(items[2].enumerated);
}

#[tokio::test]
async fn description_terms_lead_their_items() {
    let client = client().await;
    let latex = "\\begin{description}\\item[Engine] computes\\item[Loom] weaves\\end{description}";
    let events = parse_ok(&client, latex, options(pb::MarkupFormat::Latex)).await;
    let items = blocks_labelled(&events, pb::BlockLabel::ListItem);
    assert_eq!(texts(&items), ["Engine: computes", "Loom: weaves"]);
}

#[tokio::test]
async fn quotes_carry_the_quote_label() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Quote)),
        ["A quoted sentence."]
    );
}

#[tokio::test]
async fn tabular_splits_cells_drops_rules_and_carries_spans() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    let rows = table_rows(&events);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].cells[0].text, "Name");
    assert_eq!(rows[0].cells[1].text, "Role");
    assert_eq!(rows[0].cells[1].column_index, 1);
    assert_eq!(rows[1].cells[0].text, "Ada");
    assert_eq!(rows[1].cells[1].text, "Analyst and lead");
    assert_eq!(rows[1].cells[1].column_span, 2, "the multicolumn span");
    let end = events
        .iter()
        .find_map(|e| match e.event.as_ref() {
            Some(pb::parse_markup_response::Event::TableEnd(end)) => Some(end),
            _ => None,
        })
        .expect("the table closes");
    assert_eq!(end.column_count, 3, "one plain cell plus a two-wide span");
}

#[tokio::test]
async fn verbatim_keeps_its_body_and_lstlisting_declares_its_language() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    let code = blocks_labelled(&events, pb::BlockLabel::Code);
    assert_eq!(code.len(), 1);
    assert_eq!(code[0].text, "fn main() {\n    println!(\"hi\");\n}");
    assert!(code[0].language.is_none());

    let listing = parse_ok(
        &client,
        "\\begin{lstlisting}[language=Java]\nint x = 1;\n\\end{lstlisting}",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    let code = blocks_labelled(&listing, pb::BlockLabel::Code);
    assert_eq!(code[0].language.as_deref(), Some("Java"));
    assert_eq!(code[0].text, "int x = 1;");

    let tikz = parse_ok(
        &client,
        "\\begin{tikzpicture}\\draw (0,0) -- (1,1);\\end{tikzpicture}",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    let code = blocks_labelled(&tikz, pb::BlockLabel::Code);
    assert_eq!(code[0].language.as_deref(), Some("tikz"));
}

#[tokio::test]
async fn display_math_is_a_formula_with_its_label_removed() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Formula)),
        ["\\begin{equation}\nE = mc^2 \n\\end{equation}"]
    );

    let brackets = parse_ok(
        &client,
        "text\n\n$$a+b$$\n\n\\[c-d\\]\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(
        texts(&blocks_labelled(&brackets, pb::BlockLabel::Formula)),
        ["a+b", "c-d"]
    );
}

#[tokio::test]
async fn includegraphics_is_an_image_and_its_caption_follows() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    let pictures = images(&events);
    assert_eq!(pictures.len(), 1);
    assert_eq!(pictures[0].src, "figures/engine.png", "the path verbatim");
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Caption)),
        ["The engine"]
    );
}

#[tokio::test]
async fn unknown_environments_descend_with_one_aggregated_warning() {
    let client = client().await;
    let events = parse_ok(&client, LATEX, options(pb::MarkupFormat::Latex)).await;
    assert!(
        blocks_labelled(&events, pb::BlockLabel::Paragraph)
            .iter()
            .any(|p| p.text == "Text inside an unknown environment survives."),
        "the body is kept"
    );
    let unmapped = warning(&events, pb::WarningCode::UnmappedConstruct)
        .expect("the environment is named on the trailer");
    assert!(
        unmapped.message.contains("mysteryenv"),
        "{}",
        unmapped.message
    );
}

#[tokio::test]
async fn accents_and_symbols_reach_the_text_and_unknown_macros_are_named() {
    let client = client().await;
    let latex = "\\begin{document}\n\
                 Kurt G\\\"odel met Fran\\c{c}ois in a caf\\'e on Stra\\ss e 5\\mystery{}.\n\n\
                 Again\\mystery{} and \\other{kept}.\n\
                 \\end{document}\n";
    let events = parse_ok(&client, latex, options(pb::MarkupFormat::Latex)).await;
    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    assert_eq!(
        texts(&paragraphs),
        [
            "Kurt Gödel met François in a café on Straße 5.",
            "Again and kept."
        ]
    );
    let unmapped: Vec<_> = status(&events)
        .warnings
        .iter()
        .filter(|w| w.code == pb::WarningCode::UnmappedConstruct as i32)
        .map(|w| (w.message.as_str(), w.count))
        .collect();
    assert_eq!(
        unmapped,
        [
            (
                "macro `\\mystery` has no mapping; the command was dropped and its argument text kept",
                2
            ),
            (
                "macro `\\other` has no mapping; the command was dropped and its argument text kept",
                1
            ),
        ]
    );
}

#[tokio::test]
async fn theorems_and_bibliographies_map_as_docling_maps_them() {
    let client = client().await;
    let latex = "\\begin{theorem}Numbers exist.\\end{theorem}\n\n\
                 \\begin{thebibliography}{9}\n\
                 \\bibitem{menabrea1843} L. Menabrea, Sketch of the Analytical Engine.\n\
                 \\end{thebibliography}\n";
    let events = parse_ok(&client, latex, options(pb::MarkupFormat::Latex)).await;
    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    let lead = paragraphs
        .iter()
        .find(|p| p.role == "theorem")
        .expect("the theorem lead-in");
    assert_eq!(lead.text, "Theorem.");
    assert!(
        lead.spans
            .iter()
            .any(|span| styles(span).contains(&pb::SpanStyle::Bold)),
        "the theorem lead-in is bold, not Markdown markers: {:?}",
        lead.spans
    );
    let headers = blocks_labelled(&events, pb::BlockLabel::SectionHeader);
    assert!(headers.iter().any(|h| h.text == "References"));
    let items = blocks_labelled(&events, pb::BlockLabel::ListItem);
    assert_eq!(
        texts(&items),
        ["L. Menabrea, Sketch of the Analytical Engine."],
        "the key is an anchor, not a prefix on the text"
    );
    assert_eq!(items[0].anchor_id.as_deref(), Some("menabrea1843"));
}

#[tokio::test]
async fn a_fragment_without_begin_document_parses_whole() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\section{Loose}\n\nA fragment without a document environment.\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::SectionHeader)),
        ["Loose"]
    );
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        ["A fragment without a document environment."]
    );
}

#[tokio::test]
async fn sniffed_latex_dispatches_with_signature_evidence() {
    let client = client().await;
    for document in [
        "\\documentclass{article}\n\\begin{document}x\\end{document}\n",
        "\\begin{document}Just a body.\\end{document}\n",
    ] {
        let events = parse_ok(&client, document, sniff_options()).await;
        let info = info(&events);
        assert_eq!(info.format, pb::MarkupFormat::Latex as i32);
        assert_eq!(info.evidence, pb::FormatEvidence::Signature as i32);
    }
}

#[tokio::test]
async fn empty_latex_is_invalid_argument() {
    let client = client().await;
    for empty in ["", "   \n\t\n"] {
        let error = parse(&client, empty, options(pb::MarkupFormat::Latex))
            .await
            .expect_err("docling's own validity rule");
        assert_eq!(error.code(), tonic::Code::InvalidArgument, "{empty:?}");
    }
}

#[tokio::test]
async fn comments_never_reach_the_stream() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "kept % a comment\nstill kept. 100\\% escaped.\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        ["kept still kept. 100% escaped."]
    );
    assert_eq!(status(&events).counts.as_ref().unwrap().text_blocks, 1);
}

// -------------------------------------------------- anchors and geometry

/// A document whose reference graph is the point: labelled sections and
/// equations, cross references to both, a link, a footnote, and a tabular
/// preamble that declares its columns.
const ANCHORED: &str = r"\documentclass{article}
\begin{document}
\section{Method}\label{sec:method}

See \ref{sec:method} and \eqref{eq:mass}, and the
\href{https://example.com}{project page}\footnote{Hosted elsewhere.}.

\begin{equation}\label{eq:mass}
E = mc^2
\end{equation}

\begin{tabular}{|l|c|p{5cm}|}
Name & Role & Notes \\
\end{tabular}
\end{document}
";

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
async fn a_footnote_leaves_a_marker_where_it_interrupted_the_paragraph() {
    let client = client().await;
    let events = parse_ok(&client, ANCHORED, options(pb::MarkupFormat::Latex)).await;
    let notes = blocks_labelled(&events, pb::BlockLabel::Footnote);
    assert_eq!(texts(&notes), ["Hosted elsewhere."]);
    let anchor = notes[0].anchor_id.clone().expect("the body is an anchor");

    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    let marker = paragraphs
        .iter()
        .flat_map(|block| block.spans.iter())
        .find(|span| span.reference_kind == pb::ReferenceKind::Footnote as i32)
        .expect("a footnote marker");
    assert_eq!(
        marker.reference.as_deref(),
        Some(anchor.as_str()),
        "the position in the paragraph was known and is now recorded"
    );
}

#[tokio::test]
async fn the_tabular_column_specification_is_kept_as_geometry() {
    let client = client().await;
    let events = parse_ok(&client, ANCHORED, options(pb::MarkupFormat::Latex)).await;
    let start = table_starts(&events)[0];
    assert_eq!(
        start
            .columns
            .iter()
            .map(|column| column.align)
            .collect::<Vec<_>>(),
        vec![
            pb::Alignment::Left as i32,
            pb::Alignment::Center as i32,
            pb::Alignment::Justify as i32,
        ],
        "the group used to be skipped past as `not a cell`"
    );
    assert_eq!(start.columns[2].width.as_deref(), Some("5cm"));
    let rows = table_rows(&events);
    assert_eq!(rows[0].cells[0].text, "Name");
}

#[tokio::test]
async fn includegraphics_options_carry_the_declared_size() {
    let client = client().await;
    let latex = "\\documentclass{article}\n\\begin{document}\n\
        \\includegraphics[width=0.8\\textwidth,height=3cm]{figures/schéma.png}\n\
        \\includegraphics{figures/nu.png}\n\\end{document}\n";
    let events = parse_ok(&client, latex, options(pb::MarkupFormat::Latex)).await;
    let images = images(&events);
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].src, "figures/schéma.png");
    assert_eq!(
        images[0].width.as_deref(),
        Some("0.8\\textwidth"),
        "a TeX length is kept as the author wrote it, macro and all"
    );
    assert_eq!(images[0].height.as_deref(), Some("3cm"));
    assert!(images[1].width.is_none() && images[1].height.is_none());
}

/// A document with both floats, each labelled after its caption, which is
/// where LaTeX authors put a label and where it used to be claimed by the
/// wrong block.
const FLOATS: &str = "\\documentclass{article}\n\\begin{document}\n\
Voir la figure~\\ref{fig:schéma} et le tableau~\\ref{tab:résultats}.\n\n\
\\begin{figure}\n\\includegraphics{figures/schéma.png}\n\
\\caption{Le schéma}\n\\label{fig:schéma}\n\\end{figure}\n\n\
\\begin{table}\n\\begin{tabular}{lr}\nA & 1 \\\\\n\\end{tabular}\n\
\\caption{Les résultats}\n\\label{tab:résultats}\n\\end{table}\n\
\\end{document}\n";

#[tokio::test]
async fn a_float_label_names_the_float_and_not_its_caption() {
    let client = client().await;
    let events = parse_ok(&client, FLOATS, options(pb::MarkupFormat::Latex)).await;

    assert_eq!(images(&events)[0].anchor_id.as_deref(), Some("fig:schéma"));
    assert_eq!(
        table_starts(&events)[0].anchor_id.as_deref(),
        Some("tab:résultats")
    );
    for caption in blocks_labelled(&events, pb::BlockLabel::Caption) {
        assert!(
            caption.anchor_id.is_none(),
            "the caption used to claim the float's label: {caption:?}"
        );
    }
}

#[tokio::test]
async fn a_reference_reads_its_kind_off_what_it_resolved_to() {
    let client = client().await;
    let with_document = pb::ParseOptions {
        format: pb::MarkupFormat::Latex as i32,
        emit_document: true,
        ..pb::ParseOptions::default()
    };
    let events = parse_ok(&client, FLOATS, with_document).await;
    let folded = document(&events).expect("the fold was requested");
    assert!(integrity_errors(folded).is_empty());

    let spans: Vec<&doc::InlineSpan> = folded
        .texts
        .iter()
        .filter_map(|item| match item.item.as_ref()? {
            doc::base_text_item::Item::Text(text) => text.base.as_ref(),
            _ => None,
        })
        .flat_map(|base| base.spans.iter())
        .filter(|span| span.reference.is_some())
        .collect();
    assert_eq!(spans.len(), 2);

    let figure = spans
        .iter()
        .find(|span| span.reference.as_deref() == Some("fig:schéma"))
        .expect("the figure reference");
    assert_eq!(
        figure.target.as_ref().map(|target| target.r#ref.as_str()),
        Some("#/pictures/0")
    );
    assert_eq!(
        figure.reference_kind,
        Some(doc::ReferenceKind::Figure as i32),
        "the kind is read off the item, not guessed from the key's spelling"
    );

    let table = spans
        .iter()
        .find(|span| span.reference.as_deref() == Some("tab:résultats"))
        .expect("the table reference");
    assert_eq!(
        table.target.as_ref().map(|target| target.r#ref.as_str()),
        Some("#/tables/0")
    );
    assert_eq!(table.reference_kind, Some(doc::ReferenceKind::Table as i32));
}

#[tokio::test]
async fn a_leading_bom_parses_the_same_as_none() {
    let client = client().await;
    let document = "\u{feff}\\documentclass{article}\n\\begin{document}\n\\section{Intro}\nbody\n\\end{document}\n";
    let events = parse_ok(&client, document, options(pb::MarkupFormat::Latex)).await;
    let headers = blocks_labelled(&events, pb::BlockLabel::SectionHeader);
    assert_eq!(texts(&headers), ["Intro"]);
}

#[tokio::test]
async fn a_footnote_inside_flattened_text_becomes_a_footnote_block() {
    // A footnote in a heading, a table cell or a styled argument went
    // through the flattener, which dropped the body without a word.
    let document = r"\begin{document}
\section{Results\footnote{Funded by grant X.}}
Some \textbf{bold\footnote{Inside bold.}} prose.
\begin{tabular}{ll}
Cell\footnote{Inside a cell.} & two \\
\end{tabular}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, document, options(pb::MarkupFormat::Latex)).await;
    let notes: Vec<(String, String)> = common::text_blocks(&events)
        .iter()
        .filter(|block| block.label == pb::BlockLabel::Footnote as i32)
        .map(|block| {
            (
                block.text.clone(),
                block.anchor_id.clone().unwrap_or_default(),
            )
        })
        .collect();
    let bodies: Vec<&str> = notes.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(
        bodies,
        ["Funded by grant X.", "Inside bold.", "Inside a cell."],
        "{notes:?}"
    );
    let anchors: std::collections::HashSet<&str> =
        notes.iter().map(|(_, anchor)| anchor.as_str()).collect();
    assert_eq!(anchors.len(), 3, "each note has its own anchor: {notes:?}");
    assert!(!anchors.contains(""), "{notes:?}");
}

#[tokio::test]
async fn author_footnotes_follow_each_author_5681() {
    let latex = r"\documentclass{article}
\author{Alice Smith\thanks{MIT Lab} \and Bob Jones\altaffiliation{CMU Institute}}
\begin{document}
Body paragraph.
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, options(pb::MarkupFormat::Latex)).await;
    let ordered: Vec<(i32, &str, &str)> = common::text_blocks(&events)
        .iter()
        .map(|b| (b.label, b.role.as_str(), b.text.as_str()))
        .collect();
    assert_eq!(
        ordered,
        [
            (pb::BlockLabel::Paragraph as i32, "author", "Alice Smith1"),
            (pb::BlockLabel::Footnote as i32, "", "MIT Lab"),
            (pb::BlockLabel::Paragraph as i32, "author", "Bob Jones2"),
            (pb::BlockLabel::Footnote as i32, "", "CMU Institute"),
            (pb::BlockLabel::Paragraph as i32, "", "Body paragraph."),
        ]
    );
}

#[tokio::test]
async fn layout_environments_drop_layout_arguments_and_keep_content_5832() {
    let latex = r"\begin{document}
\begin{minipage}[t][4cm][b]{0.5\textwidth}
Inside minipage.
\end{minipage}
\begin{wrapfigure}{r}[1cm]{0.4\textwidth}
Inside wrapfigure.
\end{wrapfigure}
\begin{adjustwidth}{1em}{2em}
Inside adjustwidth.
\end{adjustwidth}
\begin{multicols}{2}
Inside multicols.
\end{multicols}
\begin{otherlanguage}[variant=american]{english}
Inside otherlanguage.
\end{otherlanguage}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, options(pb::MarkupFormat::Latex)).await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        [
            "Inside minipage.",
            "Inside wrapfigure.",
            "Inside adjustwidth.",
            "Inside multicols.",
            "Inside otherlanguage.",
        ]
    );
    assert!(
        status(&events).warnings.is_empty(),
        "layout environments must not emit unmapped warnings: {:?}",
        status(&events).warnings
    );
}

#[tokio::test]
async fn minted_and_lstlisting_languages_parse_with_dialects_and_braces_6012() {
    let latex = r"\begin{document}
\begin{minted}[linenos]{c++}

int main() { return 0; }
\end{minted}

\begin{lstlisting}[caption={A, B}, language={[Sharp]C}]
class Foo {}
\end{lstlisting}

\begin{lstlisting}[language={[Objective]C}]
@interface Foo
@end
\end{lstlisting}

\begin{lstlisting}[language={[Visual]Basic}]
Dim x As Integer
\end{lstlisting}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, options(pb::MarkupFormat::Latex)).await;
    let code = blocks_labelled(&events, pb::BlockLabel::Code);
    assert_eq!(code.len(), 4);
    assert_eq!(code[0].language.as_deref(), Some("c++"));
    assert_eq!(code[0].text, "int main() { return 0; }");
    assert_eq!(code[1].language.as_deref(), Some("C#"));
    assert_eq!(code[2].language.as_deref(), Some("ObjectiveC"));
    assert_eq!(code[3].language.as_deref(), Some("VisualBasic"));
}

#[tokio::test]
async fn custom_macros_expand_across_text_symbols_escapes_math_and_tabular_5192_5757_5630_5899() {
    let latex = r"\documentclass{article}
\def\gap{\hfill\medskip}
\newcommand{\wrapped}{\gap}
\newcommand{\id}[1]{#1}
\newcommand{\greet}[2][Hello]{#1, #2!}
\newcommand{\vect}[1]{\ensuremath{\mathbf{#1}}}
\newcommand{\mysec}[1]{\section{#1}}
\begin{document}
\mysec{\id{Cost \& \%}}

Paragraph one.

\wrapped

Paragraph two with \id{Path C:\textbackslash tmp.} and \id{Cost \textdollar 5 today.}
and \greet% comment
[Hi]{World} plus \greet{Reader} and \vect{\alpha}.

\begin{tabular}{ll}
\toprule
A & B \\
\cmidrule[0.5pt](lr){1-2}
\id{100\%} & \id{\& ok} \\
\bottomrule
\end{tabular}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, options(pb::MarkupFormat::Latex)).await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::SectionHeader)),
        ["Cost & %"]
    );
    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    assert_eq!(
        texts(&paragraphs),
        [
            "Paragraph one.",
            "Paragraph two with Path C:\\tmp. and Cost $5 today. and Hi, World! plus Hello, Reader! and \\mathbf{\\alpha}.",
        ]
    );
    let rows = table_rows(&events);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].cells[0].text, "100%");
    assert_eq!(rows[1].cells[1].text, "& ok");
}

fn with_document() -> pb::ParseOptions {
    pb::ParseOptions {
        format: pb::MarkupFormat::Latex as i32,
        emit_document: true,
        ..pb::ParseOptions::default()
    }
}

fn assert_fold_ok(events: &[pb::ParseMarkupResponse]) {
    let folded = document(events).expect("the fold was requested");
    assert!(
        integrity_errors(folded).is_empty(),
        "{:?}",
        integrity_errors(folded)
    );
}

#[tokio::test]
async fn theorem_and_proof_headings_use_formatting_5754() {
    let latex = r"\begin{document}
\begin{theorem}
Every even integer greater than 2 is the sum of two primes.
\end{theorem}
\begin{theorem}[Goldbach]
The same claim, named.
\end{theorem}
\begin{proof}
Left as an exercise.
\end{proof}
\begin{proof}[Sketch]
A shorter argument.
\end{proof}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    let theorem = paragraphs
        .iter()
        .find(|p| p.role == "theorem" && p.text == "Theorem.")
        .expect("the plain theorem lead-in");
    assert!(
        theorem
            .spans
            .iter()
            .any(|span| styles(span).contains(&pb::SpanStyle::Bold)
                && spanned(&theorem.text, span) == "Theorem."),
        "{:?}",
        theorem.spans
    );
    let named = paragraphs
        .iter()
        .find(|p| p.role == "theorem" && p.text.contains("Goldbach"))
        .expect("the named theorem lead-in");
    assert_eq!(named.text, "Theorem (Goldbach).");
    assert!(
        named
            .spans
            .iter()
            .any(|span| styles(span).contains(&pb::SpanStyle::Bold)),
        "{:?}",
        named.spans
    );
    let proof = paragraphs
        .iter()
        .find(|p| p.role == "proof" && p.text == "Proof.")
        .expect("the proof lead-in");
    assert!(
        proof
            .spans
            .iter()
            .any(|span| styles(span).contains(&pb::SpanStyle::Italic)
                && spanned(&proof.text, span) == "Proof."),
        "{:?}",
        proof.spans
    );
    let sketch = paragraphs
        .iter()
        .find(|p| p.role == "proof" && p.text == "Sketch.")
        .expect("the proof note");
    assert!(
        sketch
            .spans
            .iter()
            .any(|span| styles(span).contains(&pb::SpanStyle::Italic)),
        "{:?}",
        sketch.spans
    );
    for block in &paragraphs {
        assert!(!block.text.contains("**"), "{}", block.text);
        assert!(!block.text.contains("*Proof.*"), "{}", block.text);
    }
}

#[tokio::test]
async fn reference_macros_keep_keys_and_kind_5758() {
    let latex = r"\begin{document}
See \ref{sec:m}, \pageref{sec:m}, \cref{sec:m}, \Cref{sec:m}, \autoref{sec:m} and \vref{sec:m}.

As \cite{knuth84}, \citealt{knuth84}, \citealp{knuth84}, \citeauthor{knuth84} and \citeyear{knuth84} show.
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    let referring = paragraphs
        .iter()
        .find(|block| block.text.starts_with("See "))
        .expect("the referring paragraph");
    let cross: Vec<&str> = referring
        .spans
        .iter()
        .filter(|span| span.reference_kind == pb::ReferenceKind::CrossRef as i32)
        .map(|span| span.reference.as_deref().unwrap_or(""))
        .collect();
    assert_eq!(
        cross,
        ["sec:m", "sec:m", "sec:m", "sec:m", "sec:m", "sec:m"],
        "{:?}",
        referring.spans
    );
    assert!(
        !referring.text.contains("pageref") && !referring.text.contains("cref"),
        "{}",
        referring.text
    );

    let citing = paragraphs
        .iter()
        .find(|block| block.text.starts_with("As "))
        .expect("the citing paragraph");
    let cites: Vec<&str> = citing
        .spans
        .iter()
        .filter(|span| span.reference_kind == pb::ReferenceKind::Citation as i32)
        .map(|span| span.reference.as_deref().unwrap_or(""))
        .collect();
    assert_eq!(
        cites,
        ["knuth84", "knuth84", "knuth84", "knuth84", "knuth84"],
        "{:?}",
        citing.spans
    );
}

#[tokio::test]
async fn spacing_macros_keep_adjacent_words_apart_5774() {
    let latex = r"\begin{document}
one\hspace{1em}two

three\hspace*{1em}four

five\linebreak six

seven\pagebreak eight

nine\par ten

eleven\smallskip twelve

thirteen\medskip fourteen

fifteen\bigskip sixteen

seventeen\clearpage eighteen
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let joined = texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)).join(" ");
    for pair in [
        "one two",
        "three four",
        "five six",
        "seven eight",
        "nine ten",
        "eleven twelve",
        "thirteen fourteen",
        "fifteen sixteen",
        "seventeen eighteen",
    ] {
        assert!(joined.contains(pair), "missing {pair:?} in {joined:?}");
    }
    for jammed in [
        "onetwo",
        "threefour",
        "fivesix",
        "seveneight",
        "nineten",
        "eleventwelve",
        "thirteenfourteen",
        "fifteensixteen",
        "seventeeneighteen",
    ] {
        assert!(!joined.contains(jammed), "jammed {jammed:?} in {joined:?}");
    }
    assert!(!joined.contains("1em"), "hspace argument leaked: {joined}");
}

#[tokio::test]
async fn table_color_arguments_stay_out_of_cell_text_6069() {
    let latex = r"\documentclass{article}
\begin{document}
\begin{tabular}{lc}
Model & Top-1 \\
Ours & \cellcolor{green!25}79.3 \\
Ours & \cellcolor[HTML]{EFEFEF}\textbf{79.3} \\
\rowcolor{gray!20} Ours & 79.3 \\
\rowcolor[gray]{0.9}[2pt][2pt] Ours & 79.3 \\
\arrayrulecolor{gray}\midrule\arrayrulecolor[gray]{0} Ours & 79.3 \\
\doublerulesepcolor{gray} Ours & 79.3 \\
Ours & \cellcolor{green!25}[12.3, 15.1] \\
\end{tabular}
Before \rowcolors[\hline]{2}{gray!10}{white} after.
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let rows = table_rows(&events);
    let cells: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.cells.iter().map(|cell| cell.text.as_str()).collect())
        .collect();
    assert_eq!(
        cells,
        [
            vec!["Model", "Top-1"],
            vec!["Ours", "79.3"],
            vec!["Ours", "79.3"],
            vec!["Ours", "79.3"],
            vec!["Ours", "79.3"],
            vec!["Ours", "79.3"],
            vec!["Ours", "79.3"],
            vec!["Ours", "[12.3, 15.1]"],
        ],
        "{cells:?}"
    );
    for row in &cells {
        for cell in row {
            assert!(!cell.contains("green"), "{cell}");
            assert!(!cell.contains("EFEFEF"), "{cell}");
            assert!(!cell.contains("gray"), "{cell}");
            assert!(!cell.contains("HTML"), "{cell}");
        }
    }
    let paragraphs = texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph));
    assert!(
        paragraphs.iter().any(|text| text == "Before after."),
        "{paragraphs:?}"
    );
}

#[tokio::test]
async fn tabular_star_width_is_not_the_column_spec_6071() {
    let client = client().await;
    for latex in [
        r"\begin{document}\begin{tabular}[t]{lc}Model & Top-1\end{tabular}\end{document}",
        r"\begin{document}\begin{tabular*}{\textwidth}[t]{lc}Model & Top-1\end{tabular*}\end{document}",
        r"\begin{document}\begin{tabular*}{0.8\textwidth}{lc}Model & Top-1\end{tabular*}\end{document}",
        r"\begin{document}\begin{tabular}{lc}\begin{tabular}[c]{@{}c@{}}Model\end{tabular} & Top-1\end{tabular}\end{document}",
    ] {
        let events = parse_ok(&client, latex, with_document()).await;
        assert_fold_ok(&events);
        let start = table_starts(&events)[0];
        assert_eq!(
            start
                .columns
                .iter()
                .map(|column| column.align)
                .collect::<Vec<_>>(),
            vec![pb::Alignment::Left as i32, pb::Alignment::Center as i32],
            "{latex}"
        );
        let rows = table_rows(&events);
        assert_eq!(rows[0].cells[0].text, "Model", "{latex}");
        assert_eq!(rows[0].cells[1].text, "Top-1", "{latex}");
        assert!(
            !rows[0].cells[0].text.contains("textwidth"),
            "width leaked into the cell: {}",
            rows[0].cells[0].text
        );
    }
}

#[tokio::test]
async fn enumerate_markers_follow_start_resume_and_setcounter_6074() {
    let client = client().await;

    let start = parse_ok(
        &client,
        r"\begin{document}
\begin{enumerate}[start=7]
\item Seven
\item Eight
\end{enumerate}
\end{document}
",
        with_document(),
    )
    .await;
    assert_fold_ok(&start);
    let items = blocks_labelled(&start, pb::BlockLabel::ListItem);
    assert_eq!(texts(&items), ["Seven", "Eight"]);
    assert_eq!(items[0].marker.as_deref(), Some("7."));
    assert_eq!(items[1].marker.as_deref(), Some("8."));

    let resume = parse_ok(
        &client,
        r"\begin{document}
\begin{enumerate}
\item One
\item Two
\begin{enumerate}
\item Nested
\end{enumerate}
\end{enumerate}
Between the lists.
\begin{enumerate}[resume]
\item Three
\end{enumerate}
\end{document}
",
        with_document(),
    )
    .await;
    assert_fold_ok(&resume);
    let items = blocks_labelled(&resume, pb::BlockLabel::ListItem);
    assert_eq!(texts(&items), ["One", "Two", "Nested", "Three"]);
    assert!(items[0].marker.is_none());
    assert!(items[1].marker.is_none());
    assert!(items[2].marker.is_none());
    assert_eq!(items[3].marker.as_deref(), Some("3."));

    let setcounter = parse_ok(
        &client,
        r"\begin{document}
\begin{enumerate}
\setcounter{enumi}{4}
\item Five
\item Six
\setcounter{enumi}{9}
\item Ten
\end{enumerate}
\end{document}
",
        with_document(),
    )
    .await;
    assert_fold_ok(&setcounter);
    let items = blocks_labelled(&setcounter, pb::BlockLabel::ListItem);
    assert_eq!(texts(&items), ["Five", "Six", "Ten"]);
    assert_eq!(items[0].marker.as_deref(), Some("5."));
    assert_eq!(items[1].marker.as_deref(), Some("6."));
    assert_eq!(items[2].marker.as_deref(), Some("10."));

    let nested = parse_ok(
        &client,
        r"\begin{document}
\begin{enumerate}
\item Outer
\begin{enumerate}
\setcounter{enumii}{2}
\item Third
\end{enumerate}
\end{enumerate}
\end{document}
",
        with_document(),
    )
    .await;
    assert_fold_ok(&nested);
    let items = blocks_labelled(&nested, pb::BlockLabel::ListItem);
    assert_eq!(texts(&items), ["Outer", "Third"]);
    assert!(items[0].marker.is_none());
    assert_eq!(items[1].marker.as_deref(), Some("3."));

    let from_one = parse_ok(
        &client,
        r"\begin{document}
\begin{enumerate}
\setcounter{enumii}{5}
\item One
\item Two
\end{enumerate}
\end{document}
",
        with_document(),
    )
    .await;
    assert_fold_ok(&from_one);
    let items = blocks_labelled(&from_one, pb::BlockLabel::ListItem);
    assert_eq!(texts(&items), ["One", "Two"]);
    assert!(items[0].marker.is_none());
    assert!(items[1].marker.is_none());

    let folded = document(&start).expect("fold");
    let markers: Vec<Option<String>> = folded
        .texts
        .iter()
        .filter_map(|item| match item.item.as_ref()? {
            doc::base_text_item::Item::ListItem(list) => Some(list.marker.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        markers,
        [Some("7.".to_owned()), Some("8.".to_owned())],
        "document.proto ListItem.marker carries the printed number"
    );
}

#[tokio::test]
async fn a_user_definition_wins_over_every_built_in_macro_in_flattened_text() {
    let latex = r"\documentclass{article}
\newcommand{\cref}[1]{Section~\ref{#1}}
\newcommand{\citeauthor}[1]{#1 et al.}
\renewcommand{\cite}[1]{(#1)}
\renewcommand{\emph}[1]{*#1*}
\renewcommand{\cellcolor}[2]{#2 on #1}
\renewcommand{\multirow}[3]{#3 over #1}
\renewcommand{\hfill}{FILL}
\renewcommand{\setcounter}[2]{#1 is #2}
\renewcommand{\par}{ PAR }
\begin{document}
\section{As in \cref{s}}

\textbf{See \cref{s} here} and {\cref{t}}.

word\footnote{See \cref{s}.}

\setcounter{page}{4}, one\par two, \textbf{three\par four}.

\begin{figure}\caption{As in \cref{s} above}\end{figure}

\begin{tabular}{ll}
\cref{s} & \citeauthor{Knuth} \\
\cite{k} & \emph{e} \\
\cellcolor{red}{x} & \multirow{2}{*}{y} \\
a\hfill{}b & \setcounter{page}{4} \\
\end{tabular}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let rows = table_rows(&events);
    let cells: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.cells.iter().map(|cell| cell.text.as_str()).collect())
        .collect();
    assert_eq!(
        cells,
        [
            ["Section s", "Knuth et al."],
            ["(k)", "*e*"],
            ["x on red", "y over 2"],
            ["aFILLb", "page is 4"],
        ]
    );
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        [
            "See Section s here and Section t.",
            "word1",
            "page is 4, one PAR two, three PAR four.",
        ]
    );
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::SectionHeader)),
        ["As in Section s"]
    );
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Footnote)),
        ["See Section s."]
    );
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Caption)),
        ["As in Section s above"]
    );
}

#[tokio::test]
async fn a_redefined_block_macro_keeps_the_text_of_its_argument() {
    let latex = r"\documentclass{article}
\renewcommand{\section}[1]{\subsection{#1}}
\renewcommand{\subsubsection}{\@startsection{subsubsection}{3}{0pt}{1ex}{1ex}{}}
\renewcommand{\label}[1]{\oldlabel{#1}}
\renewcommand{\hline}{\noalign{\hrule height 1pt}}
\renewcommand{\cline}[1]{\oldcline{#1}}
\begin{document}
\section{Renamed}\label{sec:r}

\subsubsection{Restyled}

\begin{tabular}{l}
\hline
a \\
\cline{1-1}
b \\
\end{tabular}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::SectionHeader)),
        ["Renamed"]
    );
    // A definition without parameters only restyles the heading; its TeX
    // internals are not document text.
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        ["Restyled"]
    );
    // Neither a label nor a table rule prints, however it is redefined.
    let rows = table_rows(&events);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].cells[0].text, "a");
    assert_eq!(rows[1].cells[0].text, "b");
}

#[tokio::test]
async fn enumerate_numbers_do_not_overflow_at_either_end() {
    let client = client().await;
    for (body, expected) in [
        (
            r"\begin{enumerate}[start=-2147483648]\item a \item b\end{enumerate}",
            ["-2147483648.", "-2147483647."],
        ),
        (
            r"\begin{enumerate}[start=2147483647]\item a \item b\end{enumerate}",
            ["2147483647.", "2147483648."],
        ),
        (
            r"\begin{enumerate}\setcounter{enumi}{-2147483648}\item a \item b\end{enumerate}",
            ["-2147483647.", "-2147483646."],
        ),
        (
            r"\begin{enumerate}\setcounter{enumi}{2147483647}\item a \item b\end{enumerate}",
            ["2147483648.", "2147483649."],
        ),
        (
            r"\begin{enumerate}[start=5]\item a \setcounter{enumi}{-2147483648}\end{enumerate}
\begin{enumerate}[resume]\item b\end{enumerate}",
            ["5.", "-2147483647."],
        ),
        (
            r"\begin{enumerate}[start=5]\item a \setcounter{enumi}{2147483647}\end{enumerate}
\begin{enumerate}[resume]\item b\end{enumerate}",
            ["5.", "2147483648."],
        ),
    ] {
        let latex = format!("\\begin{{document}}\n{body}\n\\end{{document}}\n");
        let events = match parse(&client, &latex, with_document()).await {
            Ok(events) => events,
            Err(status) => panic!("{body}: {status:?}"),
        };
        assert_fold_ok(&events);
        let items = blocks_labelled(&events, pb::BlockLabel::ListItem);
        let markers: Vec<&str> = items
            .iter()
            .map(|item| item.marker.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(markers, expected, "{body}");
    }
}

#[tokio::test]
async fn layout_macro_arguments_on_the_next_line_do_not_leak() {
    let latex = r"\begin{document}
a \setcounter{page}%
{4} b \setcounter
{page}
{5} c \rowcolors%
{2}
{gray!10}%
{white} d

\begin{tabular}{ll}
\rowcolor%
{gray} \cellcolor
{green}a & \cellcolor%
{red}b \\
\arrayrulecolor
{blue} c & \doublerulesepcolor%
{pink} d \\
\end{tabular}
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let rows = table_rows(&events);
    let cells: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.cells.iter().map(|cell| cell.text.as_str()).collect())
        .collect();
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        ["a b c d"]
    );
    assert_eq!(cells, [["a", "b"], ["c", "d"]]);
}

#[tokio::test]
async fn macros_that_forbid_a_break_do_not_add_a_space() {
    let latex = r"\begin{document}
high\nolinebreak-quality, foo\nolinebreak[4]bar, a\nopagebreak.
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Paragraph)),
        ["high-quality, foobar, a."]
    );
}

#[tokio::test]
async fn a_paragraph_break_with_no_text_before_it_keeps_the_label() {
    let client = client().await;
    for command in ["par", "newpage", "clearpage", "cleardoublepage"] {
        let latex = format!(
            "\\begin{{document}}\n\\label{{p:1}} \\{command} Hello world\n\nNext\n\\end{{document}}\n"
        );
        let events = parse_ok(&client, &latex, with_document()).await;
        assert_fold_ok(&events);
        let anchors: Vec<(&str, Option<&str>)> =
            blocks_labelled(&events, pb::BlockLabel::Paragraph)
                .iter()
                .map(|block| (block.text.as_str(), block.anchor_id.as_deref()))
                .collect();
        assert_eq!(
            anchors,
            [("Hello world", Some("p:1")), ("Next", None)],
            "\\{command}"
        );
    }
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
async fn an_optional_argument_without_a_parameter_count_does_not_stop_the_parse() {
    let latex = r"\newcommand{\label}[0][x]{}
\begin{document}
\section{One}\label{sec:one}

Text.
\end{document}
";
    let client = client().await;
    let events = parse_ok(&client, latex, with_document()).await;
    assert_fold_ok(&events);
    let headers = blocks_labelled(&events, pb::BlockLabel::SectionHeader);
    assert_eq!(texts(&headers), ["One"]);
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
