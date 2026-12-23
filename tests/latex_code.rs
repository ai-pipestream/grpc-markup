// SPDX-License-Identifier: Apache-2.0

//! LaTeX code: what its environments and inline forms hold is printed as it
//! is written.

mod common;

use common::latex::{body, paragraphs, rows};
use common::{blocks_labelled, client, options, parse_ok, table_starts};
use grpc_markup::proto::v1 as pb;

/// The code blocks, each as its text and its language.
fn code(events: &[pb::ParseMarkupResponse]) -> Vec<(String, String)> {
    blocks_labelled(events, pb::BlockLabel::Code)
        .iter()
        .map(|block| {
            (
                block.text.clone(),
                block.language.clone().unwrap_or_default(),
            )
        })
        .collect()
}

#[tokio::test]
async fn code_environments_of_the_packages_are_code() {
    for name in [
        "Verbatim",
        "Verbatim*",
        "BVerbatim",
        "LVerbatim",
        "Sinput",
        "CodeInput",
    ] {
        let events = body(&format!(
            "\\begin{{{name}}}[fontsize=\\small]\ncd build && make --jobs=4\n  x--; % ''\n\\end{{{name}}}\nAfter."
        ))
        .await;
        let text = "cd build && make --jobs=4\n  x--; % ''".to_owned();
        assert_eq!(code(&events), [(text, String::new())], "{name}");
        assert_eq!(paragraphs(&events), ["After."], "{name}");
    }
}

#[tokio::test]
async fn a_code_environment_the_document_declares_is_code() {
    let client = client().await;
    let source = r"\documentclass{article}
\lstnewenvironment{shell}[1][]{\lstset{#1}}{}
\DefineVerbatimEnvironment{Session}{Verbatim}{fontsize=\small}
\newtcblisting[auto counter]{box}{listing only}
\newminted{python}{linenos}
\newminted[sql]{postgresql}{}
% \lstnewenvironment{aside}{}{}
\iffalse \lstnewenvironment{aside}{}{} \fi
\NewTCBListing%
  {late}{}{}
\begin{document}
\begin{shell}
a && b --c
\end{shell}
\begin{Session}
d && e --f
\end{Session}
\begin{box}
g && h --i
\end{box}
\begin{pythoncode}
j & k
\end{pythoncode}
\begin{sql}
l & m
\end{sql}
\begin{verbatim}
\lstnewenvironment{aside}{}{}
\end{verbatim}
\begin{aside}
Plain \emph{prose}.
\end{aside}
\begin{late}
n && o
\end{late}
\end{document}
";
    let events = parse_ok(&client, source, options(pb::MarkupFormat::Latex)).await;
    assert_eq!(
        code(&events),
        [
            ("a && b --c", ""),
            ("d && e --f", ""),
            ("g && h --i", ""),
            ("j & k", "python"),
            ("l & m", "postgresql"),
            ("\\lstnewenvironment{aside}{}{}", ""),
            ("n && o", ""),
        ]
        .map(|(text, language)| (text.to_owned(), language.to_owned()))
    );
    assert_eq!(paragraphs(&events), ["Plain prose."]);
}

#[tokio::test]
async fn code_with_commands_in_it_keeps_its_signs() {
    let events = body(
        r"\begin{alltt}a && \textbf{b} --c\end{alltt}

\begin{Verbatim}[commandchars=\\\{\}]
\PY{k}{if} a && b --c
\end{Verbatim}",
    )
    .await;
    assert_eq!(paragraphs(&events), ["a && b --c", "kif a && b --c"]);
    assert_eq!(code(&events), []);
    // What pandoc writes.
    let client = client().await;
    let source = r"\newcommand{\OperatorTok}[1]{\textcolor[rgb]{0.40,0.40,0.40}{#1}}
\DefineVerbatimEnvironment{Highlighting}{Verbatim}{commandchars=\\\{\}}
\DefineVerbatimEnvironment{Marked}{Verbatim}{fontsize=\small,% signs
  commandchars=\\\{\}}
\begin{document}
\begin{Highlighting}[]
make \OperatorTok{\&\&} run --all
\end{Highlighting}

\begin{Marked}
\OperatorTok{a} --b
\end{Marked}

\begin{Verbatim}[%
  commandchars=\\\{\}]
\OperatorTok{c} --d
\end{Verbatim}
\end{document}
";
    let events = parse_ok(&client, source, options(pb::MarkupFormat::Latex)).await;
    assert_eq!(paragraphs(&events), ["make && run --all", "a --b", "c --d"]);
}

#[tokio::test]
async fn inline_code_between_any_signs_is_as_written() {
    let events = body(
        r"\mintinline[bgcolor=x]{c}|if (a && b) x--;| and \mintinline{c}{y--}.

\path|/a--b&c|, \mintinline{sh}:ls | a--b:, \nolinkurl!http://e.org/?a=1&b=2--3! and \url|http://e.org/a%20b--c|.

\Verb|p && q--| and \Verb[fontsize=\small]+r--+.

\MakeShortVerb{\|}Now |s && t--| but\DeleteShortVerb{\|} | u | is text.

\begin{tabular}{ll}\Verb|v & w--| & x\end{tabular}",
    )
    .await;
    assert_eq!(
        paragraphs(&events),
        [
            "if (a && b) x--; and y--.",
            "/a--b&c, ls | a--b, http://e.org/?a=1&b=2--3 and http://e.org/a%20b--c.",
            "p && q-- and r--.",
            "Now s && t-- but | u | is text.",
        ]
    );
    assert_eq!(rows(&events), [["v & w--", "x"]]);
}

#[tokio::test]
async fn a_macro_in_a_literal_argument_keeps_its_dashes() {
    let events =
        body(r"\newcommand{\host}{http://a--b.org}\nolinkurl{\host/x} and \eprint[arXiv]{2401.1}")
            .await;
    assert_eq!(paragraphs(&events), ["http://a--b.org/x and [arXiv]2401.1"]);
}

#[tokio::test]
async fn code_inside_other_text_stays_in_it() {
    let events = body(
        r"\begin{tabular}{ll}
\begin{BVerbatim}
a && b --c
\end{BVerbatim} & \begin{lstlisting}[language=c]
d--;
\end{lstlisting}
\end{tabular}

A\footnote{Run \begin{Verbatim}
cd build && make
\end{Verbatim} first. \begin{Verbatim}
b
\end{Verbatim}then}

\texttt{\begin{tabular}{ll}e--f & \url{g&h}\end{tabular}}",
    )
    .await;
    assert_eq!(rows(&events), [["a && b --c", "d--;"], ["e--f", "g&h"]]);
    let notes = blocks_labelled(&events, pb::BlockLabel::Footnote);
    assert_eq!(notes[0].text, "Run cd build && make first. b then");
}

#[tokio::test]
async fn highlighted_code_keeps_the_signs_in_its_macros() {
    let events = body(
        r"\newcommand{\NormalTok}[1]{#1}\newcommand{\hlstr}[1]{\textcolor[rgb]{0,0,1}{#1}}
\begin{Highlighting}[]
git\NormalTok{ commit --amend }
\end{Highlighting}

\begin{alltt}
x <- \hlstr{''}\hlstr{--fast}
\end{alltt}

\begin{figure}\begin{alltt}\NormalTok{a --b}\end{alltt}\includegraphics{x}\end{figure}

Prose \NormalTok{p--q}.",
    )
    .await;
    assert_eq!(
        paragraphs(&events),
        ["git commit --amend", "x <- ''--fast", "a --b", "Prose p–q."]
    );
}

#[tokio::test]
async fn a_code_sign_is_a_rule_in_a_preamble() {
    let events = body(
        r"\MakeShortVerb{\|}\begin{tabular}{l|l} a & |b--| \\ \end{tabular}
\begin{tabular}{|l|c|}c & d\end{tabular}
\begin{tabular}
  {l|l} e & |f--| \\ \end{tabular}
\begin{tabular}[t]% columns
  {l|l} g & |h--| \\ \end{tabular}
\begin{tabular}{l|l}\multicolumn{1}{c|}{|i--| j} & \multicolumn{1}{|c}{k}\end{tabular}

After.",
    )
    .await;
    assert_eq!(
        rows(&events),
        [
            ["a", "b--"],
            ["c", "d"],
            ["e", "f--"],
            ["g", "h--"],
            ["i-- j", "k"]
        ]
    );
    let columns: Vec<usize> = table_starts(&events)
        .iter()
        .map(|start| start.columns.len())
        .collect();
    assert_eq!(columns, [2, 2, 2, 2, 2]);
    assert_eq!(paragraphs(&events), ["After."]);
}

#[tokio::test]
async fn code_output_that_starts_with_a_bracket_keeps_it() {
    for name in ["Soutput", "verbatim"] {
        let events = body(&format!("\\begin{{{name}}}\n[1] 4\n\\end{{{name}}}")).await;
        assert_eq!(
            code(&events),
            [("[1] 4".to_owned(), String::new())],
            "{name}"
        );
    }
}

#[tokio::test]
async fn an_option_that_only_speaks_of_commands_turns_none_on() {
    let events =
        body("\\begin{lstlisting}[caption={a, commandchars demo}]\na \\b{c}\n\\end{lstlisting}")
            .await;
    assert_eq!(code(&events), [("a \\b{c}".to_owned(), String::new())]);
}

#[tokio::test]
async fn code_environments_of_other_packages_are_code() {
    for start in [
        "{boxedverbatim}",
        "{verbatimtab}[4]",
        "{tcblisting}{listing only, boxrule=1pt}",
    ] {
        let name = &start[..=start.find('}').unwrap()];
        let events = body(&format!("\\begin{start}\na && \\b --c\n\\end{name}")).await;
        assert_eq!(
            code(&events),
            [("a && \\b --c".to_owned(), String::new())],
            "{start}"
        );
    }
    let events = body("\\begin{sphinxalltt}\na && \\textbf{b} --c\n\\end{sphinxalltt}").await;
    assert_eq!(paragraphs(&events), ["a && b --c"]);
}

#[tokio::test]
async fn options_behind_a_comment_are_no_code() {
    let events =
        body("\\begin{Verbatim}% small\n  [fontsize=\\small]\na --b\n\\end{Verbatim}").await;
    assert_eq!(code(&events), [("a --b".to_owned(), String::new())]);
}
