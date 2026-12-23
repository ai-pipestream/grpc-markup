// SPDX-License-Identifier: Apache-2.0

//! LaTeX tables: the shape of the grid, its columns, and the head and foot a
//! `longtable` repeats.

mod common;

use common::latex::{body, cells, paragraphs, rows};
use common::{client, document, options, parse_ok, table_rows, table_starts};
use grpc_markup::proto::v1 as pb;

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
            vec![cell(0, 2, "second"), cell(1, 1, "3")],
            vec![cell(1, 1, "4")],
        ]
    );
    let data = document(&events).unwrap().tables[0].data.clone().unwrap();
    assert_eq!((data.num_rows, data.num_cols), (4, 2));
}

#[tokio::test]
async fn a_huge_span_is_cut_to_the_limits_and_to_the_next_row() {
    let row = "\\multicolumn{4000000000}{c}{\\multirow{4000000000}{*}{x}} & & \\\\\n";
    let events = body(&format!(
        "\\begin{{tabular}}{{c}}\n{}\\end{{tabular}}",
        row.repeat(200)
    ))
    .await;
    // Each row states its own text, so the span above ends before it.
    let row = vec![
        (0, 1000, 1, "x".to_owned()),
        (1000, 1, 1, String::new()),
        (1001, 1, 1, String::new()),
    ];
    assert_eq!(cells(&events), vec![row; 200]);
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
async fn an_ampersand_outside_a_table_is_text() {
    let events = body("\\begin{gridlike}{lr}\nleft & right\n\\end{gridlike}\n\nAT\\&T").await;
    assert_eq!(paragraphs(&events), ["lr left & right", "AT&T"]);
}

/// Rows and columns.
type Size = (i32, i32);

/// The first row of a cell, the one past its last, and its text.
type Placed = (i32, i32, String);

/// The size of the first table, and where each cell of it is.
fn grid(events: &[pb::ParseMarkupResponse]) -> (Size, Vec<Placed>) {
    let data = document(events).expect("the fold was requested").tables[0]
        .data
        .clone()
        .expect("the table has data");
    let cells = data.table_cells.iter().map(|cell| {
        (
            cell.start_row_offset_idx,
            cell.end_row_offset_idx,
            cell.text.clone(),
        )
    });
    ((data.num_rows, data.num_cols), cells.collect())
}

#[tokio::test]
async fn a_row_with_no_cell_of_its_own_is_still_a_row() {
    let cell = |from, to, text: &str| (from, to, text.to_owned());
    for (table, size, expected, indexes) in [
        (
            r"\begin{tabular}{c}\multirow{2}{*}{A} \\ \\ B \\ \end{tabular}",
            (3, 1),
            vec![cell(0, 2, "A"), cell(2, 3, "B")],
            vec![0, 2],
        ),
        (
            r"\begin{tabular}{cc}\multirow{2}{*}{A} & \multirow{2}{*}{B} \\ & \\ C & D\end{tabular}",
            (3, 2),
            vec![
                cell(0, 2, "A"),
                cell(0, 2, "B"),
                cell(2, 3, "C"),
                cell(2, 3, "D"),
            ],
            vec![0, 2],
        ),
        (
            r"\begin{tabular}{cc}X & Y \\ \multirow{3}{*}{A} & \multirow{3}{*}{B} \\ & \\ & \\ \hline\end{tabular}",
            (4, 2),
            vec![
                cell(0, 1, "X"),
                cell(0, 1, "Y"),
                cell(1, 4, "A"),
                cell(1, 4, "B"),
            ],
            vec![0, 1],
        ),
        (
            r"\begin{tabular}{c}\multirow{9}{*}{A} \\ \\ \end{tabular}",
            (2, 1),
            vec![cell(0, 2, "A")],
            vec![0],
        ),
        (
            r"\begin{tabular}{c}A \\ \\ \hline \\ B \\ \end{tabular}",
            (2, 1),
            vec![cell(0, 1, "A"), cell(1, 2, "B")],
            vec![0, 1],
        ),
    ] {
        let events = body(table).await;
        assert_eq!(grid(&events), (size, expected), "{table}");
        let sent: Vec<u32> = table_rows(&events)
            .iter()
            .map(|row| row.row_index)
            .collect();
        assert_eq!(sent, indexes, "{table}");
        assert!(table_rows(&events).iter().all(|row| !row.cells.is_empty()));
    }
}

/// Each column of a preamble as its alignment and width.
async fn columns(preamble: &str) -> Vec<(pb::Alignment, Option<String>)> {
    let events = body(&format!("{preamble}x\\end{{tabular}}")).await;
    let columns = &table_starts(&events)[0].columns;
    columns
        .iter()
        .map(|column| (column.align(), column.width.clone()))
        .collect()
}

#[tokio::test]
async fn every_column_type_of_a_preamble_is_a_column() {
    use pb::Alignment::{Center, Justify, Left, Right, Unspecified};
    let plain = |align| (align, None);
    let wide = |align, width: &str| (align, Some(width.to_owned()));
    for (spec, expected) in [
        ("lX", vec![plain(Left), plain(Justify)]),
        (
            "LCRJ",
            vec![plain(Left), plain(Center), plain(Right), plain(Justify)],
        ),
        (
            "|l|*{3}{c|}r",
            vec![
                plain(Left),
                plain(Center),
                plain(Center),
                plain(Center),
                plain(Right),
            ],
        ),
        (
            "*{2}{l*{2}{r}}",
            vec![
                plain(Left),
                plain(Right),
                plain(Right),
                plain(Left),
                plain(Right),
                plain(Right),
            ],
        ),
        (
            "@{}l@{\\hspace{1cm}}p {3cm}@{}",
            vec![plain(Left), wide(Justify, "3cm")],
        ),
        (">{$}c<{$}>{\\bfseries}r", vec![plain(Center), plain(Right)]),
        (
            ">{\\centering}*{2}{p{1cm}}l",
            vec![wide(Center, "1cm"), wide(Justify, "1cm"), plain(Left)],
        ),
        (
            ">{\\bfseries\\centering\\arraybackslash}p{3cm}p{2cm}>{\\RaggedLeft}X",
            vec![wide(Center, "3cm"), wide(Justify, "2cm"), plain(Right)],
        ),
        (
            "S[table-format=2.1]D{.}{,}{2}w{r}{2cm}",
            vec![plain(Unspecified), plain(Unspecified), wide(Right, "2cm")],
        ),
        ("C{2cm}Y", vec![wide(Center, "2cm"), plain(Unspecified)]),
        (
            "!{\\vrule width 1pt}l|[2pt]c",
            vec![plain(Left), plain(Center)],
        ),
    ] {
        assert_eq!(
            columns(&format!("\\begin{{tabular}}{{{spec}}}")).await,
            expected,
            "{spec}"
        );
    }
    let huge = "*{999999999}{".repeat(20) + "c" + &"}".repeat(20);
    assert_eq!(
        columns(&format!("\\begin{{tabular}}{{{huge}}}"))
            .await
            .len(),
        1000
    );
}

#[tokio::test]
async fn a_width_before_the_preamble_is_not_the_preamble() {
    for name in ["tabular*", "supertabular*", "tabularx", "tabulary"] {
        let events = body(&format!(
            "\\begin{{{name}}}{{5cm}}{{lr}}a & b\\end{{{name}}}"
        ))
        .await;
        let aligned: Vec<_> = table_starts(&events)[0]
            .columns
            .iter()
            .map(|c| c.align())
            .collect();
        assert_eq!(
            aligned,
            [pb::Alignment::Left, pb::Alignment::Right],
            "{name}"
        );
        assert_eq!(rows(&events), [["a", "b"]], "{name}");
    }
}

#[tokio::test]
async fn a_longtable_is_read_as_its_first_page_prints_it() {
    let events = body(
        r"\begin{longtable}{ll}
\caption{Sizes}\label{tab:s} \\
\hline Name & Size \\ \hline
\endfirsthead
\caption[]{(continued)} \\
Name & Size (cont.) \\
\endhead
\multicolumn{2}{r}{Continued on the next page} \\
\endfoot
\hline Total & 3 \\
\endlastfoot
a & 1 \\
b & 2 \\
\end{longtable}",
    )
    .await;
    assert_eq!(
        rows(&events),
        [["Name", "Size"], ["a", "1"], ["b", "2"], ["Total", "3"]]
    );
    let heads: Vec<bool> = table_rows(&events)
        .iter()
        .map(|row| row.is_header)
        .collect();
    assert_eq!(heads, [true, false, false, false]);
    assert_eq!(table_starts(&events)[0].caption.as_deref(), Some("Sizes"));
    assert_eq!(table_starts(&events)[0].anchor_id.as_deref(), Some("tab:s"));
}

#[tokio::test]
async fn a_longtable_keeps_the_only_head_and_drops_a_foot_the_last_page_replaces() {
    let one_head =
        r"\begin{longtable}{l}Name \\ \endhead next page \\ \endfoot a \\ \end{longtable}";
    assert_eq!(
        rows(&body(one_head).await),
        [["Name"], ["a"], ["next page"]]
    );
    // The first page has a caption and no column names of its own.
    let caption_only = r"\begin{longtable}{l}\caption{T}\\ \hline \endfirsthead
\caption{T, continued}\\ Name \\ \endhead next page \\ \endfoot \endlastfoot a \\ \end{longtable}";
    let events = body(caption_only).await;
    assert_eq!(rows(&events), [["Name"], ["a"]]);
    assert_eq!(table_starts(&events)[0].caption.as_deref(), Some("T"));
    assert_eq!(paragraphs(&events), Vec::<String>::new());
}

/// The alignment of each column a preamble declares.
async fn alignments(source: &str) -> Vec<pb::Alignment> {
    let client = client().await;
    let events = parse_ok(&client, source, options(pb::MarkupFormat::Latex)).await;
    table_starts(&events)[0]
        .columns
        .iter()
        .map(pb::ColumnSpec::align)
        .collect()
}

#[tokio::test]
async fn a_column_type_of_the_document_is_what_it_stands_for() {
    use pb::Alignment::{Center, Justify, Left, Right, Unspecified};
    let types = r"\newcolumntype{I}{!{\vrule width 1.2pt}}
\newcolumntype{.}{D{.}{.}{-1}}
\newcolumntype{Z}{ll}
\newcolumntype{P}[1]{>{\raggedright}p{#1}}
\newcolumntype{R}[1]{% ragged
  >{\raggedleft\arraybackslash}m{#1}}
\newcolumntype{Y}{>{\centering}X}
\newcolumntype{A}{AA}";
    for (preamble, expected) in [
        ("lIrIc", vec![Left, Right, Center]),
        ("l.L{2cm}", vec![Left, Unspecified, Left]),
        ("Zr", vec![Left, Left, Right]),
        ("P{3cm}cR{1cm}", vec![Left, Center, Right]),
        ("*{2}{Y|}rX", vec![Center, Center, Right, Justify]),
        ("lV{3}r", vec![Left, Right]),
        ("lV{3cm}r", vec![Left, Unspecified, Right]),
        ("c:{x}c", vec![Center, Center]),
    ] {
        let source = format!(
            "{types}\n\\begin{{document}}\\begin{{tabular}}{{{preamble}}}a & b & c \\\\ \\end{{tabular}}\\end{{document}}"
        );
        assert_eq!(alignments(&source).await, expected, "{preamble}");
    }
    // One that names itself ends.
    let source = format!(
        "{types}\n\\begin{{document}}\\begin{{tabular}}{{A}}a\\end{{tabular}}\\end{{document}}"
    );
    assert!(alignments(&source).await.len() <= 1000);
}

#[tokio::test]
async fn a_line_only_later_pages_print_is_no_header() {
    for line in [
        r"\multicolumn{2}{c}{Continued} \\",
        r"\multicolumn{2}{l}{\tablename\ \thetable{} -- continued} \\ \hline",
    ] {
        let events = body(&format!(
            r"\begin{{longtable}}{{ll}}\caption{{T}}\\ \endfirsthead
{line} \endhead Name & Size \\ a & 1 \\ \end{{longtable}}"
        ))
        .await;
        assert_eq!(rows(&events), [["Name", "Size"], ["a", "1"]], "{line}");
    }
    let named = body(
        r"\begin{longtable}{ll}\caption{T}\\ \endfirsthead
\multicolumn{2}{c}{Continued} \\ Name & Size \\ \endhead a & 1 \\ \end{longtable}",
    )
    .await;
    assert_eq!(rows(&named), [["Name", "Size"], ["a", "1"]]);
    assert!(table_rows(&named)[0].is_header);
}

#[tokio::test]
async fn an_empty_row_under_any_span_is_a_row() {
    let events =
        body(r"\begin{tabular}{lll}X & \multirow{3}{*}{A} & 1\\ \\ Y & & 2\\ \end{tabular}").await;
    let data = document(&events).unwrap().tables[0].data.clone().unwrap();
    assert_eq!((data.num_rows, data.num_cols), (3, 3));
    let span = data
        .table_cells
        .iter()
        .find(|cell| cell.text == "A")
        .map(|cell| (cell.start_row_offset_idx, cell.end_row_offset_idx));
    assert_eq!(span, Some((0, 3)));
}

#[tokio::test]
async fn the_length_behind_an_extra_line_is_no_cell_text() {
    let events = body(r"\begin{tabular}{l}a \\ \addlinespace[2pt] b \\ \end{tabular}").await;
    assert_eq!(rows(&events), [["a"], ["b"]]);
}

#[tokio::test]
async fn a_spanning_cell_written_over_lines_shows_only_its_text() {
    let events = body(
        r"\begin{tabular}{ll}
\multicolumn{2}{c}%
  {Top} \\
\multicolumn{2}
  {|c|}
  {Next} \\
\multirow{2}{*}%
  {Side} & a \\ & b
\end{tabular}",
    )
    .await;
    assert_eq!(
        rows(&events),
        [vec!["Top"], vec!["Next"], vec!["Side", "a"], vec!["b"]]
    );
}
