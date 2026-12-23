// SPDX-License-Identifier: Apache-2.0

//! What a LaTeX document prints reaches the stream, and what it does not
//! print stays out: table shapes, captions, layout arguments, front matter.

mod common;

use common::{
    blocks_labelled, client, document, images, options, parse_ok, table_rows, table_starts, texts,
};
use grpc_markup::document::v1 as doc;
use grpc_markup::document_fold::integrity_errors;
use grpc_markup::proto::v1 as pb;

/// The events of one LaTeX body, the folded Document among them.
async fn body(latex: &str) -> Vec<pb::ParseMarkupResponse> {
    let client = client().await;
    let source =
        format!("\\documentclass{{article}}\n\\begin{{document}}\n{latex}\n\\end{{document}}\n");
    let options = pb::ParseOptions {
        emit_document: true,
        ..options(pb::MarkupFormat::Latex)
    };
    let events = parse_ok(&client, &source, options).await;
    let folded = document(&events).expect("the fold was requested");
    assert_eq!(integrity_errors(folded), Vec::<String>::new());
    events
}

fn paragraphs(events: &[pb::ParseMarkupResponse]) -> Vec<String> {
    texts(&blocks_labelled(events, pb::BlockLabel::Paragraph))
}

/// Each row as `(column, column span, row span, text)` cells.
fn cells(events: &[pb::ParseMarkupResponse]) -> Vec<Vec<(u32, u32, u32, String)>> {
    table_rows(events)
        .iter()
        .map(|row| {
            row.cells
                .iter()
                .map(|cell| {
                    (
                        cell.column_index,
                        cell.column_span,
                        cell.row_span,
                        cell.text.clone(),
                    )
                })
                .collect()
        })
        .collect()
}

fn rows(events: &[pb::ParseMarkupResponse]) -> Vec<Vec<String>> {
    cells(events)
        .into_iter()
        .map(|row| row.into_iter().map(|(.., text)| text).collect())
        .collect()
}

fn text_at<'d>(folded: &'d doc::Document, reference: &str) -> &'d str {
    let index: usize = reference
        .strip_prefix("#/texts/")
        .and_then(|index| index.parse().ok())
        .expect("a text ref");
    match folded.texts[index].item.as_ref() {
        Some(doc::base_text_item::Item::Text(text)) => &text.base.as_ref().unwrap().text,
        other => panic!("not a text item: {other:?}"),
    }
}

/// The captions of each picture, then of each table.
fn captions(events: &[pb::ParseMarkupResponse]) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    let folded = document(events).expect("the fold was requested");
    let resolve = |refs: &[doc::RefItem]| {
        refs.iter()
            .map(|caption| text_at(folded, &caption.r#ref).to_owned())
            .collect::<Vec<_>>()
    };
    (
        folded
            .pictures
            .iter()
            .map(|picture| resolve(&picture.captions))
            .collect(),
        folded
            .tables
            .iter()
            .map(|table| resolve(&table.captions))
            .collect(),
    )
}

// ---------------------------------------------------------------- tables

#[tokio::test]
async fn cells_under_a_multirow_keep_their_own_column() {
    let events = body(
        r"\begin{tabular}{c|c|cc}
\multirow{2}{*}{\begin{tabular}[c]{@{}c@{}}No.\\ layers\end{tabular}} & \multirow{2}*{Kind} & \multicolumn{2}{c}{Score} \\
 & & low & high \\
\multicolumn{2}{c}{\multirow{2}{*}{both}} & 1 & 2 \\
\multicolumn{2}{c}{} & 3 & \\
\end{tabular}",
    )
    .await;
    let cell = |column, columns, rows, text: &str| (column, columns, rows, text.to_owned());
    assert_eq!(
        cells(&events),
        [
            vec![
                cell(0, 1, 2, "No. layers"),
                cell(1, 1, 2, "Kind"),
                cell(2, 2, 1, "Score")
            ],
            vec![cell(2, 1, 1, "low"), cell(3, 1, 1, "high")],
            vec![
                cell(0, 2, 2, "both"),
                cell(2, 1, 1, "1"),
                cell(3, 1, 1, "2")
            ],
            vec![cell(2, 1, 1, "3"), cell(3, 1, 1, "")],
        ]
    );
    let data = document(&events).unwrap().tables[0].data.clone().unwrap();
    assert_eq!((data.num_rows, data.num_cols), (4, 4));
}

#[tokio::test]
async fn a_multirow_that_states_too_many_rows_ends_at_the_next_text() {
    let events = body(
        r"\begin{tabular}{ll}
\multirow{3}{*}{first} & 1 \\
 & 2 \\
\multirow{9}{*}{second} & 3 \\
 & 4 \\
\end{tabular}",
    )
    .await;
    let cell = |column, rows, text: &str| (column, 1, rows, text.to_owned());
    assert_eq!(
        cells(&events),
        [
            vec![cell(0, 2, "first"), cell(1, 1, "1")],
            vec![cell(1, 1, "2")],
            vec![cell(0, 9, "second"), cell(1, 1, "3")],
            vec![cell(1, 1, "4")],
        ]
    );
    let data = document(&events).unwrap().tables[0].data.clone().unwrap();
    assert_eq!((data.num_rows, data.num_cols), (4, 2));
}

#[tokio::test]
async fn a_huge_span_costs_no_memory_and_no_time() {
    let row = "\\multicolumn{4000000000}{c}{\\multirow{4000000000}{*}{x}} & & \\\\\n";
    let events = body(&format!(
        "\\begin{{tabular}}{{c}}\n{}\\end{{tabular}}",
        row.repeat(200)
    ))
    .await;
    assert_eq!(table_rows(&events).len(), 200);
}

#[tokio::test]
async fn row_ends_drop_their_extra_space_and_keep_a_bracket_that_is_text() {
    let events = body(
        r"\begin{tabular}{ll}
A & B \\[2pt]
C & D \\*[-0.5\baselineskip]
[x] & E \tabularnewline
F & \\ [y] & G \\ & \\
H & I
\end{tabular}",
    )
    .await;
    assert_eq!(
        rows(&events),
        [
            vec!["A", "B"],
            vec!["C", "D"],
            vec!["[x]", "E"],
            vec!["F", ""],
            vec!["[y]", "G"],
            vec!["", ""],
            vec!["H", "I"],
        ]
    );
}

#[tokio::test]
async fn every_tabular_environment_is_a_table() {
    for (open, name) in [
        (r"\begin{tabularx}{\textwidth}[t]{lX}", "tabularx"),
        (r"\begin{tabulary}{10cm}{LR}", "tabulary"),
        (r"\begin{longtable}[c]{lr}", "longtable"),
        (r"\begin{supertabular}{lr}", "supertabular"),
        (r"\begin{xltabular}[c]{\linewidth}{lX}", "xltabular"),
    ] {
        let events = body(&format!(
            "{open}\n\\caption[Short]{{All parts}}\\label{{tab:x}}\\\\\n\\hline\nA & B \\\\\n\
             \\endfirsthead\n\\endhead\n1 & 2 \\\\\n\\end{{{name}}}"
        ))
        .await;
        assert_eq!(rows(&events), [vec!["A", "B"], vec!["1", "2"]], "{name}");
        let start = table_starts(&events)[0];
        assert_eq!(start.caption.as_deref(), Some("All parts"), "{name}");
        assert_eq!(start.anchor_id.as_deref(), Some("tab:x"), "{name}");
        assert_eq!(paragraphs(&events), Vec::<String>::new(), "{name}");
    }
}

#[tokio::test]
async fn a_macro_that_holds_a_whole_row_makes_its_cells() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\newcommand{\\head}{Name & Size \\\\ \\hline}\n\\begin{document}\n\
         \\begin{tabular}{ll}\\head a & 1 \\\\ \\end{tabular}\n\\end{document}\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(rows(&events), [vec!["Name", "Size"], vec!["a", "1"]]);
}

#[tokio::test]
async fn an_alignment_tab_outside_a_table_is_a_break_and_not_text() {
    let events = body("\\begin{gridlike}{lr}\nleft & right\n\\end{gridlike}\n\nAT\\&T").await;
    assert_eq!(paragraphs(&events), ["lr left right", "AT&T"]);
}

// -------------------------------------------------------------- captions

#[tokio::test]
async fn a_table_owns_its_caption_on_either_side_of_the_body() {
    let events = body(
        r"\begin{table}
\begin{tabular}{l}A\end{tabular}
\caption{After the body}
\end{table}
\begin{table}
\caption{\label{tab:b}Before the body}
\resizebox{\textwidth}{!}{\begin{tabular}{l}B\end{tabular}}
\end{table}
\begin{figure}
\caption{Of the picture}
\includegraphics{a.png}
\end{figure}
\begin{figure}
\caption{Of the next picture}
\includegraphics{b.png}
\end{figure}",
    )
    .await;
    let (pictures, tables) = captions(&events);
    assert_eq!(tables, [["After the body"], ["Before the body"]]);
    assert_eq!(pictures, [["Of the picture"], ["Of the next picture"]]);
    assert_eq!(
        table_starts(&events)[1].anchor_id.as_deref(),
        Some("tab:b"),
        "a label inside the caption names the float"
    );
    assert_eq!(paragraphs(&events), Vec::<String>::new());
}

#[tokio::test]
async fn sub_captions_stay_with_their_part_and_the_caption_with_the_first() {
    let events = body(
        r"\begin{figure}
\begin{subfigure}[b]{0.4\textwidth}
\includegraphics{a.png}
\caption{Part one}\label{fig:a}
\end{subfigure}
\begin{subfigure}{0.4\textwidth}
\includegraphics{b.png}
\caption{Part two}
\end{subfigure}
\caption{Both parts}
\label{fig:both}
\end{figure}
\begin{figure*}
\subfloat[Left\label{fig:l}]{\includegraphics{l.png}}
\subfigure[Right]{\includegraphics{r.png}}
\subcaptionbox{Boxed}{\includegraphics{x.png}}
\caption{Three parts}
\end{figure*}
\includegraphics{alone.png}",
    )
    .await;
    let (pictures, _) = captions(&events);
    assert_eq!(
        pictures,
        [
            vec!["Part one", "Both parts"],
            vec!["Part two"],
            vec!["Left", "Three parts"],
            vec!["Right"],
            vec!["Boxed"],
            vec![],
        ]
    );
    let pictures = images(&events);
    assert_eq!(pictures[0].anchor_id.as_deref(), Some("fig:a"));
    assert_eq!(pictures[2].anchor_id.as_deref(), Some("fig:l"));
    let both = blocks_labelled(&events, pb::BlockLabel::Caption)
        .into_iter()
        .find(|caption| caption.text == "Both parts")
        .expect("the caption of the figure");
    assert_eq!(
        both.anchor_id.as_deref(),
        Some("fig:both"),
        "the picture has the label of its part, so the figure's goes on its caption"
    );
    assert_eq!(paragraphs(&events), Vec::<String>::new());
}

#[tokio::test]
async fn the_caption_of_a_float_without_a_picture_stays_out_of_the_next_one() {
    let events = body(
        r"\begin{figure}
\input{drawing}
\caption{Drawn elsewhere}
\end{figure}
\begin{figure}
\includegraphics{b.png}
\end{figure}",
    )
    .await;
    assert_eq!(captions(&events).0, [Vec::<String>::new()]);
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Caption)),
        ["Drawn elsewhere"]
    );
}

#[tokio::test]
async fn captionof_names_its_kind_and_does_not_print_it() {
    let events = body(
        r"\begin{wrapfigure}{r}{0.3\textwidth}
\begin{tabular}{l}A\end{tabular}
\captionof{table}{\small \textbf{The model.}}
\end{wrapfigure}
\begin{center}
\includegraphics{c.png}
\captionof*{figure}{The picture}
\end{center}",
    )
    .await;
    let (pictures, tables) = captions(&events);
    assert_eq!(tables, [["The model."]]);
    assert_eq!(pictures, [["The picture"]]);
    assert_eq!(paragraphs(&events), Vec::<String>::new());
}

// ------------------------------------------------------ layout arguments

#[tokio::test]
async fn index_entries_and_other_unprinted_arguments_stay_out_of_the_text() {
    let events = body(
        r"A term\index{term!sub|see{other}} with \index[names]{Ada}an entry.\glossary{x}

\setlength\extrarowheight{2pt}\setlength{\tabcolsep}{4pt}\addtolength\foo{1cm}Next.

\looseness=-1 Loose. \parskip 0.5ex plus 1pt minus .2ex Tight. \vskip 0.2in Below.
\kern-1.5em Kerned. \hfuzz = 2.5pt Wide. \parindent=0.5\textwidth Half.

\thispagestyle{empty}\pagenumbering{roman}\fancyhead[L]{Running}\addtocounter{page}{-1}Styled.",
    )
    .await;
    assert_eq!(
        paragraphs(&events),
        [
            "A term with an entry.",
            "Next.",
            "Loose. Tight. Below. Kerned. Wide. Half.",
            "Styled."
        ]
    );
}

#[tokio::test]
async fn what_iffalse_switches_off_is_not_text() {
    let events = body(
        "On.\\iffalse Off \\iftrue in \\fi \\\\ off \\else Else.\\fi\n\n\\iffalse gone\\fi Kept.",
    )
    .await;
    assert_eq!(paragraphs(&events), ["On. Else.", "Kept."]);
}

#[tokio::test]
async fn the_older_picture_macros_are_pictures() {
    let events = body(
        "\\begin{figure}\\epsfig{file=figs/a.eps,width=5cm}\\caption{Old}\\end{figure}\n\\epsfbox{b--1.eps}",
    )
    .await;
    let sources: Vec<(&str, Option<&str>)> = images(&events)
        .iter()
        .map(|image| (image.src.as_str(), image.width.as_deref()))
        .collect();
    assert_eq!(sources, [("figs/a.eps", Some("5cm")), ("b--1.eps", None)]);
    assert_eq!(captions(&events).0, [vec!["Old"], vec![]]);
    assert_eq!(paragraphs(&events), Vec::<String>::new());
}

#[tokio::test]
async fn a_layout_macro_takes_only_its_own_arguments() {
    let events = body(
        "\\vspace*{\\fill}\n{\\Huge The Title}\n\nA\\index{a} [note] and \\pagestyle{empty} {kept}.",
    )
    .await;
    assert_eq!(paragraphs(&events), ["The Title", "A [note] and kept."]);
}

#[tokio::test]
async fn boxes_keep_their_content_and_lose_their_geometry() {
    let events = body(
        r"\makebox[\textwidth][c]{centred} \parbox[t]{2in}{par} \raisebox{1ex}[0pt]{up}
\scalebox{0.5}{half} \rotatebox[origin=c]{90}{turned} \fcolorbox{red}{white}{boxed}
\foreignlanguage{french}{mot} \hyperref[sec:x]{the section} \makecell[l]{two \\ lines}.

\makebox[\textwidth][c]{\includegraphics[width=1cm]{a.png}}

\resizebox{!}{2cm}{\begin{tabular}{l}cell\end{tabular}}",
    )
    .await;
    assert_eq!(
        paragraphs(&events),
        ["centred par up half turned boxed mot the section two lines."]
    );
    assert_eq!(images(&events)[0].src, "a.png");
    assert_eq!(rows(&events), [["cell"]]);
}

#[tokio::test]
async fn declarations_in_the_body_print_nothing() {
    let events = body(
        r"\DeclareMathOperator{\argmin}{arg\,min}\DeclareMathOperator*{\Tr}{Tr}\newif\ifdraft
\let\oldsection\section \gdef\gone{lost}\newsavebox{\mybox}\captionsetup[figure]{font=small}
\ExplSyntaxOn \keys_set:nn { stm / title } { nologo } \ExplSyntaxOff
\begin{CJK*}{UTF8}{gbsn}Text.\end{CJK*}",
    )
    .await;
    assert_eq!(paragraphs(&events), ["Text."]);
}

// ------------------------------------------------------------------ text

#[tokio::test]
async fn dashes_and_quotes_are_the_characters_latex_prints() {
    let events = body(
        "``Quoted'' text---with 1--2 dashes, well-known, don't.\n\n\
         \\texttt{--flag} \\verb|a--b & 50% {x| \\lstinline[language=C]!i--! $a--b$ \
         \\url{https://e.org/a--b?x=1&y=%20z}\\label{sec:a--b} \\ref{sec:a--b}",
    )
    .await;
    assert_eq!(
        paragraphs(&events),
        [
            "“Quoted” text—with 1–2 dashes, well-known, don't.",
            "--flag a--b & 50% {x i-- a--b https://e.org/a--b?x=1&y=%20z sec:a--b",
        ]
    );
    let paragraph = blocks_labelled(&events, pb::BlockLabel::Paragraph)[1];
    assert_eq!(paragraph.anchor_id.as_deref(), Some("sec:a--b"));
    assert!(
        paragraph
            .spans
            .iter()
            .any(|span| span.hyperlink.as_deref() == Some("https://e.org/a--b?x=1&y=%20z")),
        "{:?}",
        paragraph.spans
    );
}

#[tokio::test]
async fn text_symbols_reach_the_text() {
    let events = body(
        "\\textasciigrave{}kill\\textasciigrave{} \\textquotesingle{}x\\textquotesingle{} \
         5\\texttimes{}4\\textpm{}\\textonehalf{} \\textmu{}m",
    )
    .await;
    assert_eq!(paragraphs(&events), ["`kill` 'x' 5×4±½ µm"]);
}

#[tokio::test]
async fn a_display_environment_keeps_the_name_its_body_needs() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\newcommand{\\be}{\\begin{equation}}\\newcommand{\\ee}{\\end{equation}}\n\
         \\def\\R{\\mathbb{R}}\n\\begin{document}\n\
         \\begin{align*}a &= b \\\\ c &= d \\label{eq:x}\\end{align*}\n\
         \\begin{equation}[A,B]=0\\end{equation}\n\
         \\begin{displaymath}x\\end{displaymath}\n\
         \\be x \\in \\R \\ee Then text.\n\\end{document}\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Formula)),
        [
            "\\begin{align*}a &= b \\\\ c &= d \\end{align*}",
            "\\begin{equation}[A,B]=0\\end{equation}",
            "x",
            "\\begin{equation} x \\in \\mathbb{R} \\end{equation}",
        ]
    );
    assert_eq!(paragraphs(&events), ["Then text."]);
}

#[tokio::test]
async fn an_environment_the_document_defines_over_a_formula_is_a_formula() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\newcommand{\\half}{\\frac{1}{2}}\n\\newenvironment{eqn}{\\begin{equation}}{\\end{equation}}\n\
         \\newenvironment{disp}{\\par $$}{$$}\n\\begin{document}\n\
         \\begin{eqn}x = \\half\\end{eqn}\n\\begin{disp}\\bar{y}\\end{disp}\n\\end{document}\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Formula)),
        [
            "\\begin{equation}x = \\frac{1}{2}\\end{equation}",
            "\\bar{y}"
        ]
    );
}

#[tokio::test]
async fn an_abstract_before_the_body_is_kept() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\title{T}\n\\begin{abstract}What we did.\\end{abstract}\n\\begin{document}\n\
         \\maketitle\nText.\n\\end{document}\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::SectionHeader)),
        ["Abstract"]
    );
    assert_eq!(paragraphs(&events), ["What we did.", "Text."]);
}

#[tokio::test]
async fn a_footnote_mark_points_at_the_note_it_numbers() {
    let events = body(
        "One\\footnote{First.} two\\footnotemark[1] three\\footnotemark.\\footnotetext{Second.}",
    )
    .await;
    let notes: Vec<(String, Option<String>)> = blocks_labelled(&events, pb::BlockLabel::Footnote)
        .iter()
        .map(|note| (note.text.clone(), note.anchor_id.clone()))
        .collect();
    let note = |text: &str, anchor: &str| (text.to_owned(), Some(anchor.to_owned()));
    assert_eq!(
        notes,
        [note("First.", "footnote-1"), note("Second.", "footnote-2")]
    );
    let marks: Vec<Option<String>> = blocks_labelled(&events, pb::BlockLabel::Paragraph)
        .iter()
        .flat_map(|block| block.spans.iter())
        .map(|span| span.reference.clone())
        .collect();
    let mark = |key: &str| Some(key.to_owned());
    assert_eq!(
        marks,
        [mark("footnote-1"), mark("footnote-1"), mark("footnote-2")]
    );
}

#[tokio::test]
async fn a_note_of_an_environment_is_not_lost() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\newtheorem{lem}[thm]{Lemma}\\newtheorem*{crit}{Compactness Criterion}\n\
         \\begin{document}\n\\begin{lem}[Ruan]One.\\end{lem}\n\\begin{crit}Two.\\end{crit}\n\
         \\begin{sketch}[of the proof]Three.\\end{sketch}\n\
         \\begin{algorithm}[htbp!]Four.\\end{algorithm}\n\
         \\begin{mybox}[title=x]Five.\\end{mybox}\n\\end{document}\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(
        paragraphs(&events),
        [
            "Lemma (Ruan).",
            "One.",
            "Compactness Criterion.",
            "Two.",
            "of the proof",
            "Three.",
            "Four.",
            "Five.",
        ]
    );
}

#[tokio::test]
async fn an_environment_with_items_is_a_list() {
    let events = body("\\begin{steps}\n\\item One\n\\item Two\n\\end{steps}").await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::ListItem)),
        ["One", "Two"]
    );
}

#[tokio::test]
async fn a_heading_prints_one_form_of_a_texorpdfstring() {
    let events =
        body("\\section{On \\texorpdfstring{$K_0$}{K0} groups}\\footnotetext{Late.}").await;
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::SectionHeader)),
        ["On K_0 groups"]
    );
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Footnote)),
        ["Late."]
    );
}

// ---------------------------------------------------------- front matter

#[tokio::test]
async fn each_part_of_the_front_matter_is_its_own_block() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\title{T}\n\\author[0000-0002]{Ada}\\author{Bob \\And Eve}\n\\affil[1]{Dept. of Engines}\n\
         \\begin{document}\n\
         \\affiliation{First Institute}\n\\affiliation{Second Institute}\n\\email{ada@x.org}\n\
         \\institute{Lab A\\\\ \\email{\\{a,b\\}@lab.org} \\and Lab B}\n\\end{document}\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    let blocks: Vec<(String, String)> = blocks_labelled(&events, pb::BlockLabel::Paragraph)
        .iter()
        .map(|block| (block.role.clone(), block.text.clone()))
        .collect();
    let block = |role: &str, text: &str| (role.to_owned(), text.to_owned());
    assert_eq!(
        blocks,
        [
            block("author", "Ada [0000-0002]"),
            block("author", "Bob"),
            block("author", "Eve"),
            block("affiliation", "[1] Dept. of Engines"),
            block("affiliation", "First Institute"),
            block("affiliation", "Second Institute"),
            block("email", "ada@x.org"),
            block("affiliation", "Lab A"),
            block("email", "{a,b}@lab.org"),
            block("affiliation", "Lab B"),
        ]
    );
}
