// SPDX-License-Identifier: Apache-2.0

//! LaTeX floats: which picture or table a caption and a label belong to.

mod common;

use common::latex::{body, captions, paragraphs};
use common::{blocks_labelled, client, images, options, parse_ok, table_starts, texts};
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
    assert_eq!(anchors(&events), (vec!["fig"], vec!["", "code", "tab"]));
    assert_eq!(
        roles(&events),
        [("", "Shown"), ("listing", "Code"), ("algorithm", "Steps")]
            .map(|(role, text)| (role.to_owned(), text.to_owned()))
    );
}
