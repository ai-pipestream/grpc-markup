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
