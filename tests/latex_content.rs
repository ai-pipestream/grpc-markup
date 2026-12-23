// SPDX-License-Identifier: Apache-2.0

//! What a LaTeX document prints reaches the stream, and what it does not
//! print stays out: layout arguments, characters, front matter.

mod common;

use common::latex::{body, captions, paragraphs, rows};
use common::{blocks_labelled, client, images, options, parse_ok, text_blocks, texts};
use grpc_markup::proto::v1 as pb;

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
async fn a_test_that_takes_arguments_does_not_open_a_conditional() {
    for off in [
        r"\ifthenelse{x}{y}{z}",
        r"\ifdef{\x}{y}{z}",
        r"\ifdef\x{y}{z}",
        r"\ifstrequal{a}{b}{c}{d}",
        r"\ifmine{a}{b}",
        r"$a \iff b$",
        r"\ifCLASSINFOpdf in \else out \fi",
        r"\ifdefined\x in \fi \ifnum1<2 in \fi \ifx\a\b in\fi",
        "it % \\fi\n",
    ] {
        let events = body(&format!(r"On. \iffalse {off} off \fi Kept.")).await;
        assert_eq!(paragraphs(&events), ["On. Kept."], "{off}");
    }
    // `\newif` says that a name is a conditional, a group behind it or not.
    let events = body(r"\newif\ifdraft On. \iffalse \ifdraft{\bf a}\fi off \fi Kept.").await;
    assert_eq!(paragraphs(&events), ["On. Kept."]);
    // A name that is none after all costs what is off, not the document.
    let events = body(r"On. \iffalse \ifodd off \fi Kept.").await;
    assert_eq!(paragraphs(&events), ["On. Kept."]);
}

#[tokio::test]
async fn code_that_shows_a_delimiter_macro_is_left_as_written() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\newcommand{\\be}{\\begin{equation}}\\newcommand{\\ee}{\\end{equation}}\n\\begin{document}\n\
         Write \\verb|\\be| and \\verb*+\\ee+ or \\lstinline[language=TeX]{\\be} here.\n\
         \\be x \\ee\n\\end{document}\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(paragraphs(&events), ["Write \\be and \\ee or \\be here."]);
    assert_eq!(
        texts(&blocks_labelled(&events, pb::BlockLabel::Formula)),
        ["\\begin{equation} x \\end{equation}"]
    );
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

#[tokio::test]
async fn a_footnote_in_styled_text_leaves_the_sentence_whole() {
    use pb::BlockLabel::{Footnote, ListItem, Paragraph};
    let events = body(
        r"See \textbf{bold\footnote{n1}} text. {\em Group\footnote{n2} too.}

Read \href{http://u.org}{site\footnote{n3}} now.

\begin{itemize}\item \textcolor{red}{X\footnote{n4}} y\end{itemize}",
    )
    .await;
    let found: Vec<(pb::BlockLabel, &str)> = text_blocks(&events)
        .iter()
        .map(|block| (block.label(), block.text.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (Paragraph, "See bold1 text. Group2 too."),
            (Footnote, "n1"),
            (Footnote, "n2"),
            (Paragraph, "Read site3 now."),
            (Footnote, "n3"),
            (ListItem, "X4 y"),
            (Footnote, "n4"),
        ]
    );
    let blocks = text_blocks(&events);
    let bold = blocks[0]
        .spans
        .iter()
        .find(|span| span.styles.contains(&(pb::SpanStyle::Bold as i32)))
        .and_then(|span| span.range);
    assert_eq!(bold.map(|range| (range.start, range.end)), Some((4, 9)));
    assert!(
        blocks[3]
            .spans
            .iter()
            .any(|span| span.hyperlink.as_deref() == Some("http://u.org")),
        "the link is kept"
    );
}

#[tokio::test]
async fn what_iffalse_skips_ends_at_its_own_fi() {
    for (skipped, name) in [
        (r"\iffalse \newif\ifanonymous \anonymoustrue \fi", "newif"),
        (r"\iffalse \newif \ifanonymous \fi", "newif and a blank"),
        (r"\iffalse \ifoot[x]{y} \fi", "optional argument"),
        (r"\iffalse \ifmine\foo{y}{n} off \fi", "an unknown test"),
        (r"\iffalse \ifstrict a\else b\fi \fi", "a class's own"),
        (
            r"\iffalse \ifstrequal{a}{b}{\ifx a b c\fi}{d} \fi",
            "etoolbox",
        ),
    ] {
        let events = body(&format!(
            "One. {skipped}\n\n\\section{{Two}}\n\nThree. \\iffalse gone \\fi Four."
        ))
        .await;
        assert_eq!(paragraphs(&events), ["One.", "Three. Four."], "{name}");
        assert_eq!(
            blocks_labelled(&events, pb::BlockLabel::SectionHeader).len(),
            1,
            "{name}"
        );
    }
}

#[tokio::test]
async fn an_address_in_a_sentence_and_the_label_of_a_list_stay_in_place() {
    let events = body(
        r"Write to \email{a@b.org}, please.

\begin{inparaenum}[(i)]\item one \item two\end{inparaenum}

\begin{equation}\label{eq:none}\end{equation}",
    )
    .await;
    let texts: Vec<&str> = text_blocks(&events)
        .iter()
        .map(|block| block.text.as_str())
        .collect();
    assert_eq!(texts, ["Write to a@b.org, please.", "one", "two"]);
}

#[tokio::test]
async fn an_ampersand_in_an_argument_is_kept() {
    let events = body(
        r"See \nolinkurl{http://e.org/?a=1&b=2--3} and \web{x&y}.

A \doi{10.1/a--b} and \mintinline{c}{x-- & 'y'}, not \emph{p--q}. See \path{/a}.

\begin{tabular}{ll}\nolinkurl{http://e.org/?a=1&b=2} & c\end{tabular}",
    )
    .await;
    assert_eq!(
        paragraphs(&events),
        [
            "See http://e.org/?a=1&b=2--3 and x&y.",
            "A 10.1/a--b and x-- & 'y', not p–q. See /a."
        ]
    );
    assert_eq!(rows(&events), [["http://e.org/?a=1&b=2", "c"]]);
}
