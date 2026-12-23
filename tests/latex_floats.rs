// SPDX-License-Identifier: Apache-2.0

//! LaTeX floats: which picture or table a caption and a label belong to.

mod common;

use common::latex::{body, captions, paragraphs};
use common::{
    blocks_labelled, client, images, options, parse_ok, table_rows, table_starts, text_blocks,
    texts,
};
use grpc_markup::proto::v1 as pb;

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

#[tokio::test]
async fn a_subcaptionbox_takes_its_width_and_position() {
    for form in [
        r"\subcaptionbox{Cap}[3cm]{\includegraphics{a.png}}",
        r"\subcaptionbox{Cap}[0.4\linewidth][c]{\includegraphics{a.png}}",
        "\\subcaptionbox[Short]{Cap}%\n  [3cm]%\n  {\\includegraphics{a.png}}",
        "\\subcaptionbox*{Cap}%\n{\\includegraphics{a.png}}",
        "\\subfloat[Cap]%\n{\\includegraphics{a.png}}",
    ] {
        let events = body(&format!(
            "\\begin{{figure}}{form}\\caption{{Whole}}\\end{{figure}}"
        ))
        .await;
        assert_eq!(captions(&events).0, [["Cap", "Whole"]], "{form}");
        assert_eq!(paragraphs(&events), Vec::<String>::new(), "{form}");
    }
}

#[tokio::test]
async fn each_captionof_goes_to_its_own_kind_with_its_own_label() {
    let events = body(
        r"\begin{minipage}{\textwidth}
\includegraphics{a.png}
\captionof{figure}{The picture}\label{fig:a}
\begin{tabular}{l}A\end{tabular}
\captionof{table}{The table}\label{tab:a}
\end{minipage}
Text.",
    )
    .await;
    let (pictures, tables) = captions(&events);
    assert_eq!(
        (pictures, tables),
        (
            vec![vec!["The picture".to_owned()]],
            vec![vec!["The table".to_owned()]]
        )
    );
    assert_eq!(images(&events)[0].anchor_id.as_deref(), Some("fig:a"));
    assert_eq!(table_starts(&events)[0].anchor_id.as_deref(), Some("tab:a"));
    let text = blocks_labelled(&events, pb::BlockLabel::Paragraph);
    assert_eq!(
        (texts(&text), text[0].anchor_id.clone()),
        (vec!["Text.".to_owned()], None)
    );
}

#[tokio::test]
async fn a_label_in_a_caption_is_kept_beside_the_label_of_the_float() {
    let events = body(
        r"\begin{figure}
\includegraphics{a.png}
\caption{Words\label{fig:cap}}
\label{fig:pic}
\end{figure}
See \ref{fig:cap} and \ref{fig:pic}.",
    )
    .await;
    assert_eq!(images(&events)[0].anchor_id.as_deref(), Some("fig:pic"));
    let caption = blocks_labelled(&events, pb::BlockLabel::Caption)[0];
    assert_eq!(caption.anchor_id.as_deref(), Some("fig:cap"));
}

#[tokio::test]
async fn a_float_inside_layout_environments_is_captioned_once() {
    for (open, close) in [
        (r"\begin{center}", r"\end{center}"),
        (r"\begin{center}\begin{center}", r"\end{center}\end{center}"),
        (r"\begin{itemize}\item ", r"\end{itemize}"),
        (r"\begin{figure}\begin{center}", r"\end{center}\end{figure}"),
        (
            r"\begin{figure}\begin{itemize}\item ",
            r"\end{itemize}\end{figure}",
        ),
        (r"\begin{figure}\fbox{{", r"}}\end{figure}"),
        (
            r"\begin{figure}\begin{minipage}{3cm}",
            r"\end{minipage}\end{figure}",
        ),
    ] {
        let events = body(&format!(
            "{open}\\includegraphics{{a.png}}\\caption{{Words}}\\label{{fig:a}}{close}\n\nText."
        ))
        .await;
        let found: Vec<String> = texts(&blocks_labelled(&events, pb::BlockLabel::Caption));
        assert_eq!(found, ["Words"], "{open}");
        assert_eq!(captions(&events).0, [["Words"]], "{open}");
        let paragraphs = blocks_labelled(&events, pb::BlockLabel::Paragraph);
        assert_eq!(texts(&paragraphs), ["Text."], "{open}");
        assert_eq!(paragraphs[0].anchor_id, None, "{open}");
    }
}

#[tokio::test]
async fn a_path_or_key_a_macro_supplies_keeps_its_dashes() {
    let client = client().await;
    let events = parse_ok(
        &client,
        "\\newcommand{\\pathx}{a--b.png}\\newcommand{\\key}{sec:x--y}\n\\begin{document}\n\
         \\section{S}\\label{\\key}\n\\includegraphics{\\pathx}\n\n\
         See \\ref{\\key}, \\url{http://e.org/\\pathx} and \\pathx.\n\\end{document}\n",
        options(pb::MarkupFormat::Latex),
    )
    .await;
    assert_eq!(images(&events)[0].src, "a--b.png");
    let header = blocks_labelled(&events, pb::BlockLabel::SectionHeader)[0];
    assert_eq!(header.anchor_id.as_deref(), Some("sec:x--y"));
    assert_eq!(
        paragraphs(&events),
        ["See sec:x--y, http://e.org/a--b.png and a–b.png."]
    );
}

/// The role and the text of every caption block.
fn roles(events: &[pb::ParseMarkupResponse]) -> Vec<(String, String)> {
    blocks_labelled(events, pb::BlockLabel::Caption)
        .iter()
        .map(|caption| (caption.role.clone(), caption.text.clone()))
        .collect()
}

/// The anchor of every picture, then of every caption block.
fn anchors(events: &[pb::ParseMarkupResponse]) -> (Vec<&str>, Vec<&str>) {
    let pictures = images(events);
    let captions = blocks_labelled(events, pb::BlockLabel::Caption);
    (
        pictures
            .iter()
            .map(|picture| picture.anchor_id.as_deref().unwrap_or(""))
            .collect(),
        captions
            .iter()
            .map(|caption| caption.anchor_id.as_deref().unwrap_or(""))
            .collect(),
    )
}

#[tokio::test]
async fn alignment_inside_a_float_makes_no_part_of_it() {
    for (open, close) in [
        (r"\begin{center}", r"\end{center}"),
        (r"\begin{minipage}{3cm}", r"\end{minipage}"),
        (
            r"\begin{center}\begin{minipage}{3cm}",
            r"\end{minipage}\end{center}",
        ),
    ] {
        let one = body(&format!(
            r"\begin{{figure}}{open}\includegraphics{{a}}\caption{{Whole}}\label{{w}}{close}\end{{figure}}"
        ))
        .await;
        assert_eq!(roles(&one), [(String::new(), "Whole".to_owned())], "{open}");
        assert_eq!(anchors(&one), (vec!["w"], vec![""]), "{open}");
        let parts = body(&format!(
            r"\begin{{figure}}{open}
\begin{{subfigure}}{{3cm}}\includegraphics{{a}}\caption{{A}}\label{{a}}\end{{subfigure}}
\begin{{subfigure}}{{3cm}}\includegraphics{{b}}\caption{{B}}\label{{b}}\end{{subfigure}}
\caption{{Whole}}\label{{w}}{close}\end{{figure}}"
        ))
        .await;
        assert_eq!(
            captions(&parts).0,
            [vec!["A", "Whole"], vec!["B"]],
            "{open}"
        );
        assert_eq!(
            anchors(&parts),
            (vec!["a", "b"], vec!["", "w", ""]),
            "{open}"
        );
    }
    // A piece with a `\caption` is a numbered figure, not a part of one.
    let beside = body(
        r"\begin{figure}
\begin{minipage}{3cm}\includegraphics{a}\caption{A}\label{a}\end{minipage}
\begin{minipage}{3cm}\includegraphics{b}\caption{B}\label{b}\end{minipage}
\end{figure}",
    )
    .await;
    assert_eq!(captions(&beside).0, [["A"], ["B"]]);
    assert!(roles(&beside).iter().all(|(role, _)| role.is_empty()));
    assert_eq!(anchors(&beside).0, ["a", "b"]);
}

#[tokio::test]
async fn a_part_without_a_caption_keeps_its_label() {
    for part in ["subfigure", "minipage"] {
        let events = body(&format!(
            r"\begin{{figure}}
\begin{{{part}}}{{3cm}}\includegraphics{{a}}\end{{{part}}}
\begin{{{part}}}{{3cm}}\includegraphics{{b}}\label{{b}}\end{{{part}}}
\caption{{W}}\label{{w}}\end{{figure}}
\begin{{figure}}
\begin{{{part}}}{{3cm}}\includegraphics{{c}}\label{{c}}\end{{{part}}}
\begin{{{part}}}{{3cm}}\includegraphics{{d}}\label{{d}}\end{{{part}}}
\caption{{V}}\label{{v}}\end{{figure}}"
        ))
        .await;
        assert_eq!(
            anchors(&events),
            (vec!["w", "b", "c", "d"], vec!["", "v"]),
            "{part}"
        );
    }
}

#[tokio::test]
async fn no_label_of_a_float_is_lost() {
    for (float, expected) in [
        (
            r"\includegraphics{a}\caption{A}\label{x}\label{y}",
            ("y", "x"),
        ),
        (
            r"\label{y}\includegraphics{a}\caption{A}\label{x}",
            ("y", "x"),
        ),
        (
            r"\label{x}\includegraphics{a}\label{y}\caption{A}",
            ("y", "x"),
        ),
        (r"\includegraphics{a}\caption{\label{y}}", ("y", "")),
    ] {
        let events = body(&format!(r"\begin{{figure}}{float}\end{{figure}}")).await;
        let (pictures, captions) = anchors(&events);
        assert_eq!(pictures, [expected.0], "{float}");
        assert_eq!(
            captions.first().copied().unwrap_or(""),
            expected.1,
            "{float}"
        );
    }
}

#[tokio::test]
async fn each_of_several_captions_goes_to_the_picture_it_stands_at() {
    for (order, name) in [
        (
            r"\includegraphics{a}\caption{F1}\label{f1}\includegraphics{b}\caption{F2}\label{f2}",
            "below",
        ),
        (
            r"\caption{F1}\label{f1}\includegraphics{a}\caption{F2}\label{f2}\includegraphics{b}",
            "above",
        ),
        (
            r"\includegraphics{a}\captionof{figure}{F1}\label{f1}\includegraphics{b}\captionof{figure}{F2}\label{f2}",
            "captionof",
        ),
        (
            r"\begin{minipage}{3cm}\includegraphics{a}\end{minipage}\begin{minipage}{3cm}\caption{F1}\label{f1}\end{minipage}
\begin{minipage}{3cm}\includegraphics{b}\end{minipage}\begin{minipage}{3cm}\caption{F2}\label{f2}\end{minipage}",
            "beside",
        ),
        (
            r"\caption{F1}\label{f1}\includegraphics{a}\includegraphics{b}\caption{F2}\label{f2}",
            "outside",
        ),
        (
            r"\includegraphics{a}\caption{F1}\label{f1}\caption{F2}\label{f2}\includegraphics{b}",
            "between",
        ),
    ] {
        for float in ["figure", "center"] {
            if float == "center" && name == "beside" {
                continue;
            }
            let events = body(&format!(r"\begin{{{float}}}{order}\end{{{float}}}")).await;
            assert_eq!(captions(&events).0, [["F1"], ["F2"]], "{name} {float}");
            assert_eq!(anchors(&events).0, ["f1", "f2"], "{name} {float}");
        }
    }
    let tables = body(
        r"\begin{table}
\begin{tabular}{l}A\end{tabular}\caption{T1}\label{t1}
\begin{tabular}{l}B\end{tabular}\caption{T2}\label{t2}
\end{table}",
    )
    .await;
    assert_eq!(captions(&tables).1, [["T1"], ["T2"]]);
    let starts = table_starts(&tables);
    assert_eq!(starts[0].anchor_id.as_deref(), Some("t1"));
    assert_eq!(starts[1].anchor_id.as_deref(), Some("t2"));
    // A caption behind the last picture belongs to it.
    let late = body(
        r"\begin{figure}\caption{F1}\includegraphics{a}\caption{F2}\includegraphics{b}\caption{F3}\end{figure}",
    )
    .await;
    assert_eq!(
        captions(&late).0,
        [vec!["F1"], vec!["F2"]],
        "a picture takes one caption by standing next to it"
    );
    assert_eq!(
        roles(&late).last(),
        Some(&("figure".to_owned(), "F3".to_owned()))
    );
}

#[tokio::test]
async fn a_captionof_the_kind_a_float_does_not_show_leaves_it_to_its_caption() {
    let events = body(
        r"\begin{figure}
\includegraphics{a}
\captionof{table}{T1\label{tab:in}}
\label{fig:outer}
\caption{F1}
\end{figure}",
    )
    .await;
    assert_eq!(captions(&events).0, [["F1"]]);
    assert_eq!(anchors(&events), (vec!["fig:outer"], vec!["", "tab:in"]));
    assert_eq!(
        roles(&events),
        [
            (String::new(), "F1".to_owned()),
            ("table".to_owned(), "T1".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_captionof_takes_an_entry_for_the_list() {
    let events = body(
        r"\begin{center}\includegraphics{a}\captionof{figure}[Short]{Long caption}\end{center}
\begin{center}\begin{tabular}{l}A\end{tabular}\captionof{table}[Short]{Long table}\end{center}
\begin{longtable}{l}\captionof{table}[S]{LongCap}\\ B \\ \end{longtable}",
    )
    .await;
    let (pictures, tables) = captions(&events);
    assert_eq!(pictures, [["Long caption"]]);
    assert_eq!(tables, [["Long table"], ["LongCap"]]);
    assert_eq!(paragraphs(&events), Vec::<String>::new());
}

#[tokio::test]
async fn a_figure_that_lays_its_pictures_out_in_a_table_captions_the_table() {
    let events = body(
        r"\begin{figure}
\begin{tabular}{cc}\includegraphics{a}&\includegraphics{b}\\left&right\end{tabular}
\caption{Side by side}\label{fig:both}
\end{figure}
\begin{figure}\includegraphics{c}\caption{Alone}\label{fig:c}\end{figure}",
    )
    .await;
    // Pictures in cells make no blocks, so the table is what is shown.
    assert_eq!(images(&events).len(), 1);
    let (pictures, tables) = captions(&events);
    assert_eq!(tables, [["Side by side"]]);
    assert_eq!(pictures, [["Alone"]]);
    assert_eq!(
        table_starts(&events)[0].anchor_id.as_deref(),
        Some("fig:both")
    );
    assert_eq!(anchors(&events), (vec!["fig:c"], vec![""]));
}

#[tokio::test]
async fn a_captionof_another_type_leaves_the_picture_to_its_caption() {
    let events = body(
        r"\begin{figure}\captionof{listing}{Code}\label{code}
\includegraphics{a}\caption{Shown}\label{fig}\end{figure}
\begin{table}\begin{tabular}{l}A\end{tabular}\captionof{algorithm}{Steps}\label{tab}\end{table}",
    )
    .await;
    let (pictures, tables) = captions(&events);
    assert_eq!(pictures, [["Shown"]]);
    assert_eq!(tables, [Vec::<String>::new()]);
    assert_eq!(anchors(&events), (vec!["fig"], vec!["code", "", "tab"]));
    assert_eq!(
        roles(&events),
        [("listing", "Code"), ("", "Shown"), ("algorithm", "Steps")]
            .map(|(role, text)| (role.to_owned(), text.to_owned()))
    );
}

/// Every table as its caption and its anchor.
fn tables_of(events: &[pb::ParseMarkupResponse]) -> Vec<(String, String)> {
    table_starts(events)
        .iter()
        .map(|table| {
            (
                table.caption.clone().unwrap_or_default(),
                table.anchor_id.clone().unwrap_or_default(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_picture_a_macro_makes_takes_the_caption_it_stands_at() {
    const MACROS: &str = r"\newcommand{\img}[1]{\includegraphics[width=3cm]{#1}}
\newcommand{\wide}[1]{\img{#1}}
\newcommand{\framed}[1]{\textbf{x}#1}
\newcommand{\tbl}[1]{\begin{tabular}{l}#1\end{tabular}}
\newcommand{\plain}{\\includegraphics}
";
    let (a, b) = (r"\caption{A}\label{a}", r"\caption{B}\label{b}");
    let piece = |inner: &str| format!(r"\begin{{minipage}}{{3cm}}{inner}\end{{minipage}}");
    for float in [
        format!(r"\img{{a}}{a}\img{{b}}{b}"),
        format!(r"{a}\wide{{a}}{b}\wide{{b}}"),
        format!(r"\includegraphics{{a}}{a}\img{{b}}{b}"),
        format!(r"\framed{{\includegraphics{{a}}}}{a}\framed{{\img{{b}}}}{b}"),
        format!(r"\plain{{}}\img{{a}}{a}\img{{b}}{b}"),
        piece(&format!(r"\img{{a}}{a}")) + &piece(&format!(r"\img{{b}}{b}")),
    ] {
        let events = body(&format!(r"{MACROS}\begin{{figure}}{float}\end{{figure}}")).await;
        assert_eq!(captions(&events).0, [["A"], ["B"]], "{float}");
        assert_eq!(anchors(&events).0, ["a", "b"], "{float}");
        assert!(roles(&events).iter().all(|(role, _)| role.is_empty()));
    }
    let expected = [("A", "a"), ("B", "b")].map(|(c, l)| (c.to_owned(), l.to_owned()));
    let tables = body(&format!(
        r"{MACROS}\begin{{table}}{a}\tbl{{x}}{b}\tbl{{y}}\end{{table}}"
    ))
    .await;
    assert_eq!(tables_of(&tables), expected);
    // Each kind has its own, and a legend leaves the caption to the picture.
    let both = body(
        &(MACROS.to_owned()
            + r"\begin{center}\img{a}\captionof{figure}{A}\label{a}
\begin{tabular}{l}x\end{tabular}\captionof{table}{B}\label{b}\end{center}
\begin{figure}\img{c}\begin{tabular}{l}legend\end{tabular}\caption{C}\label{c}\end{figure}
\begin{figure}\tbl{\img{d}}\caption{D}\label{d}\end{figure}"),
    )
    .await;
    assert_eq!(captions(&both).0, [["A"], ["C"]]);
    assert_eq!(anchors(&both).0, ["a", "c"]);
    assert_eq!(
        tables_of(&both),
        [("B", "b"), ("", ""), ("D", "d")].map(|(c, l)| (c.to_owned(), l.to_owned()))
    );
}

#[tokio::test]
async fn the_label_of_a_whole_table_survives_those_of_its_parts() {
    let part = |name: &str| {
        format!(
            r"\begin{{subtable}}{{3cm}}\begin{{tabular}}{{l}}1\end{{tabular}}\caption{{{0}}}\label{{{1}}}\end{{subtable}}",
            name.to_uppercase(),
            name
        )
    };
    let whole = r"\caption{W}\label{w}";
    let long = r"\begin{longtable}{l}\caption{A}\label{a}\\ 1 \\ \end{longtable}";
    let boxed = r"\subfloat[A\label{a}]{\begin{tabular}{l}1\end{tabular}}";
    for (float, tables) in [
        (format!("{}{}{whole}", part("a"), part("b")), 2),
        (format!("{whole}{}{}", part("a"), part("b")), 2),
        (
            format!(r"\label{{w}}{}{}\caption{{W}}", part("a"), part("b")),
            2,
        ),
        (format!("{long}{whole}"), 1),
        (format!("{boxed}{whole}"), 1),
    ] {
        let events = body(&format!(r"\begin{{table}}{float}\end{{table}}")).await;
        let expected = [("A", "a"), ("B", "b")].map(|(c, l)| (c.to_owned(), l.to_owned()));
        assert_eq!(tables_of(&events), expected[..tables], "{float}");
        assert_eq!(
            roles(&events),
            [("table".to_owned(), "W".to_owned())],
            "{float}"
        );
        assert_eq!(anchors(&events).1, ["w"], "{float}");
    }
}

#[tokio::test]
async fn the_caption_of_a_part_in_a_cell_is_kept() {
    let events = body(
        r"\begin{figure}\begin{tabular}{ccc}
\subfloat[Loss \emph{over} time]{\includegraphics{loss}} & \subfigure[List][Accuracy]{\includegraphics{acc}}
& \subcaptionbox[List]{Speed}{\includegraphics{speed}}
\end{tabular}\caption{Training curves}\end{figure}",
    )
    .await;
    let cells: Vec<String> = table_rows(&events)[0]
        .cells
        .iter()
        .map(|cell| cell.text.clone())
        .collect();
    assert_eq!(
        cells,
        ["Loss over time loss", "Accuracy acc", "Speed speed"]
    );
}

#[tokio::test]
async fn captions_of_unstated_kind_go_with_pictures_and_tables_in_order() {
    let grid = r"\begin{tabular}{cc}\includegraphics{x}&\includegraphics{y}\end{tabular}";
    for float in ["figure", "table"] {
        let events = body(&format!(
            r"\begin{{{float}}}{grid}\caption{{A}}\label{{a}}
\includegraphics{{b}}\caption{{B}}\label{{b}}\end{{{float}}}"
        ))
        .await;
        assert_eq!(
            tables_of(&events),
            [("A".to_owned(), "a".to_owned())],
            "{float}"
        );
        assert_eq!(captions(&events).0, [["B"]], "{float}");
        assert_eq!(anchors(&events), (vec!["b"], vec![""]), "{float}");
    }
}

/// The text of every block with text, in order.
fn in_order(events: &[pb::ParseMarkupResponse]) -> Vec<(pb::BlockLabel, String)> {
    text_blocks(events)
        .iter()
        .map(|block| (block.label(), block.text.trim().to_owned()))
        .collect()
}

#[tokio::test]
async fn a_caption_nothing_takes_stands_where_it_is_written() {
    let drawing = |name: &str| format!("\\begin{{verbatim}}\n{name}\n\\end{{verbatim}}");
    for (open, close) in [
        ("", ""),
        (r"\begin{minipage}{3cm}", r"\end{minipage}"),
        (r"\begin{center}", r"\end{center}"),
    ] {
        let events = body(&format!(
            r"\begin{{figure}}{open}{}\caption{{A}}\label{{a}}{close}
{open}{}\caption{{B}}{close}\label{{b}}\end{{figure}}",
            drawing("one"),
            drawing("two"),
        ))
        .await;
        assert_eq!(
            in_order(&events),
            [
                (pb::BlockLabel::Code, "one"),
                (pb::BlockLabel::Caption, "A"),
                (pb::BlockLabel::Code, "two"),
                (pb::BlockLabel::Caption, "B"),
            ]
            .map(|(label, text)| (label, text.to_owned())),
            "{open}"
        );
        assert_eq!(anchors(&events).1, ["a", "b"], "{open}");
    }
    let listing = body(&format!(
        r"\begin{{figure}}Before\captionof{{algorithm}}{{Steps}}\label{{s}}{}
\includegraphics{{p}}\caption{{Shown}}\label{{p}}\end{{figure}}",
        drawing("code")
    ))
    .await;
    assert_eq!(
        in_order(&listing),
        [
            (pb::BlockLabel::Paragraph, "Before"),
            (pb::BlockLabel::Caption, "Steps"),
            (pb::BlockLabel::Code, "code"),
            (pb::BlockLabel::Caption, "Shown"),
        ]
        .map(|(label, text)| (label, text.to_owned()))
    );
    assert_eq!(anchors(&listing), (vec!["p"], vec!["s", ""]));
}

/// Every picture as its source, its captions and its anchor.
fn pictures_of(events: &[pb::ParseMarkupResponse]) -> Vec<String> {
    images(events)
        .iter()
        .zip(captions(events).0)
        .map(|(picture, captions)| {
            let anchor = picture.anchor_id.as_deref().unwrap_or("");
            format!("{} {} {anchor}", picture.src, captions.join("+"))
        })
        .collect()
}

#[tokio::test]
async fn a_caption_goes_with_the_nearest_of_several_pictures_in_a_box() {
    const TWO: &str = r"\newcommand{\two}[2]{\includegraphics{#1}\hfill\includegraphics{#2}}";
    let row = |inner: &str| format!(r"\begin{{minipage}}{{9cm}}{inner}\end{{minipage}}");
    let (a, b) = (r"\caption{A}\label{a}", r"\caption{B}\label{b}");
    let pair = r"\includegraphics{a1}\includegraphics{a2}";
    for (float, expected) in [
        (
            row(pair) + a + &row(r"\includegraphics{b}") + b,
            vec!["a1  ", "a2 A a", "b B b"],
        ),
        (
            format!(r"{TWO}\two{{a1}}{{a2}}{a}\two{{b1}}{{b2}}{b}"),
            vec!["a1  ", "a2 A a", "b1  ", "b2 B b"],
        ),
        (
            format!(r"{a}\includegraphics{{p}}\includegraphics{{q}}{b}\includegraphics{{r}}"),
            vec!["p A a", "q  ", "r B b"],
        ),
        (
            format!(r"\includegraphics{{p}}{a}\includegraphics{{q}}\includegraphics{{r}}{b}"),
            vec!["p A a", "q  ", "r B b"],
        ),
        // As many captions as pictures, one of them a note.
        (
            format!(r"{pair}{a}\includegraphics{{c}}{b}\caption*{{Source: x}}"),
            vec!["a1  ", "a2 A a", "c B b"],
        ),
        (
            format!(r"\includegraphics{{p}}\caption{{}}\includegraphics{{q}}{b}"),
            vec!["p  ", "q B b"],
        ),
        // A box with its own caption leaves the other pictures theirs.
        (
            row(&format!(r"\includegraphics{{p}}{a}")) + r"\includegraphics{q}" + b,
            vec!["p A a", "q B b"],
        ),
    ] {
        let events = body(&format!(r"\begin{{figure}}{float}\end{{figure}}")).await;
        assert_eq!(pictures_of(&events), expected, "{float}");
    }
    let mixed = body(&format!(
        r"\begin{{figure}}{}{a}{b}\end{{figure}}",
        row(r"\begin{tabular}{l}x\end{tabular}\includegraphics{b}")
    ))
    .await;
    assert_eq!(pictures_of(&mixed), ["b B b"]);
    assert_eq!(tables_of(&mixed), [("A".to_owned(), "a".to_owned())]);
    let notes = body(
        r"\begin{table}\caption{T}\begin{tabular}{l}1\end{tabular}
\begin{tabular}{l}2\end{tabular}\caption*{Notes}\end{table}",
    )
    .await;
    assert_eq!(
        tables_of(&notes),
        [("T", ""), ("", "")].map(|(c, l)| (c.to_owned(), l.to_owned()))
    );
    assert_eq!(roles(&notes), [("table".to_owned(), "Notes".to_owned())]);
}

#[tokio::test]
async fn a_caption_a_macro_makes_belongs_to_the_float() {
    let mixed = body(
        r"\newcommand{\pic}[2]{\includegraphics{#1}\caption{#2}\label{#1}}
\begin{figure}\pic{a}{A}\includegraphics{b}\caption{B}\label{b}\end{figure}",
    )
    .await;
    assert_eq!(pictures_of(&mixed), ["a A a", "b B b"]);
    let sources = body(
        r"\newcommand{\source}[1]{\caption*{Source: #1}}
\begin{figure}\caption{One}\includegraphics{a}\source{own}\end{figure}
\begin{figure}\caption{Two}\includegraphics{b}\source{ours}\end{figure}",
    )
    .await;
    assert_eq!(pictures_of(&sources), ["a One ", "b Two "]);
    assert_eq!(
        roles(&sources),
        [
            ("", "One"),
            ("figure", "Source: own"),
            ("", "Two"),
            ("figure", "Source: ours")
        ]
        .map(|(role, text)| (role.to_owned(), text.to_owned()))
    );
    let parts = body(
        r"\newcommand{\sub}[2]{\parbox{3cm}{\includegraphics{#1}\caption*{#2}}}
\begin{figure}\sub{a}{Left}\sub{b}{Right}\caption{Whole}\end{figure}",
    )
    .await;
    assert_eq!(pictures_of(&parts), ["a Left ", "b Right "]);
    assert_eq!(
        roles(&parts).last(),
        Some(&("figure".to_owned(), "Whole".to_owned()))
    );
    // In a box it is a picture too, and what prints nothing is none.
    let boxed = body(
        r"\newcommand{\img}[1]{\includegraphics{#1}}\newcommand{\hide}[1]{}
\begin{figure}\hide{\img{no}}\fbox{\img{a}}\caption{A}\fbox{\img{b}}\caption{B}\end{figure}",
    )
    .await;
    assert_eq!(pictures_of(&boxed), ["a A ", "b B "]);
    assert_eq!(paragraphs(&boxed), Vec::<String>::new());
}

#[tokio::test]
async fn a_captionof_part_or_of_nothing_shown_names_what_it_states() {
    let parts = body(
        r"\begin{figure}\includegraphics{a}\captionof{subfigure}{A}\label{a}
\includegraphics{b}\captionof{figure*}{B}\label{b}\end{figure}
\begin{figure}\includegraphics{c}\caption{C}\end{figure}",
    )
    .await;
    assert_eq!(pictures_of(&parts), ["a A a", "b B b", "c C "]);
    let bare = body(r"\includegraphics{a}\captionof{listing}{Code}").await;
    assert_eq!(pictures_of(&bare), ["a  "]);
    assert_eq!(roles(&bare), [("listing".to_owned(), "Code".to_owned())]);
}

#[tokio::test]
async fn a_picture_that_makes_no_block_is_not_one_of_the_float() {
    let notes = body(
        r"\begin{figure}\footnote{\includegraphics{foot}}\includegraphics{a}\caption{A}
\includegraphics{b}\caption{B}\end{figure}
\begin{figure}\marginpar{\includegraphics{side}}\includegraphics{c}\caption{C}
\includegraphics{d}\caption{D}\end{figure}
\begin{figure}\includegraphics{}\includegraphics{{}}
\begin{filecontents}{x.tex}\includegraphics{x}\end{filecontents}\includegraphics{e}\caption{E}
\includegraphics{f}\caption{F}\end{figure}",
    )
    .await;
    assert_eq!(
        pictures_of(&notes),
        ["a A ", "b B ", "c C ", "d D ", "e E ", "f F "]
    );
    let icons = body(
        r"\begin{figure}\begin{subfigure}{3cm}\includegraphics{a}
\caption{Sub \includegraphics{icon}}\end{subfigure}
\includegraphics{b}\caption{B}\includegraphics{c}\caption{C}\end{figure}
\begin{figure}\subcaptionbox{Box \includegraphics{icon}}{\includegraphics{d}}
\includegraphics{e}\caption{E}\includegraphics{f}\caption{F}\end{figure}",
    )
    .await;
    assert_eq!(
        pictures_of(&icons),
        ["a Sub icon ", "b B ", "c C ", "d Box icon ", "e E ", "f F "]
    );
}

#[tokio::test]
async fn a_picture_takes_its_numbered_caption_before_one_without_a_number() {
    let events = body(
        r"\begin{figure}\caption*{Title}\includegraphics{a}\caption{A}\label{a}\end{figure}
\begin{figure}\captionof{table}{T}\label{t}\begin{tabular}{l}1\end{tabular}\caption*{Source}
\includegraphics{b}\caption{B}\label{b}\end{figure}
\begin{figure}\caption*{Note}\caption{C}\includegraphics{c}\includegraphics{d}\end{figure}",
    )
    .await;
    assert_eq!(pictures_of(&events), ["a A a", "b B b", "c C ", "d  "]);
    assert_eq!(
        roles(&events),
        [
            ("", "A"),
            ("figure", "Title"),
            ("", "B"),
            ("figure", "Source"),
            ("", "C"),
            ("figure", "Note")
        ]
        .map(|(role, text)| (role.to_owned(), text.to_owned()))
    );
}

#[tokio::test]
async fn a_box_around_a_captioned_box_has_no_caption_by_that() {
    let events = body(
        r"\begin{figure}\begin{minipage}{6cm}
\begin{minipage}{3cm}\includegraphics{a}\caption{A}\end{minipage}
\includegraphics{b}\end{minipage}\caption{B}\label{b}\end{figure}
\begin{figure}\begin{minipage}{6cm}\begin{center}\includegraphics{c}\caption{C}\end{center}
\end{minipage}\begin{minipage}{6cm}\includegraphics{d}\end{minipage}\caption{D}\end{figure}
\begin{figure}\textbf{\begin{minipage}{3cm}\includegraphics{e}\caption{E}\end{minipage}
\includegraphics{f}}\caption{F}\end{figure}
\begin{figure}\begin{subfigure}{6cm}\begin{minipage}{3cm}\includegraphics{g}\captionof{figure}{G}
\end{minipage}\includegraphics{h}\end{subfigure}\caption{H}\end{figure}",
    )
    .await;
    assert_eq!(
        pictures_of(&events),
        [
            "a A ", "b B b", "c C ", "d D ", "e E ", "f F ", "g G ", "h H "
        ]
    );
}
