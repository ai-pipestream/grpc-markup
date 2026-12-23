// SPDX-License-Identifier: Apache-2.0

//! LaTeX code: what its environments and inline forms hold is printed as it
//! is written.

mod common;

use common::latex::{body, paragraphs, rows};
use common::{blocks_labelled, client, options, parse_ok};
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
        ]
        .map(|(text, language)| (text.to_owned(), language.to_owned()))
    );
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
\DefineVerbatimEnvironment{Marked}{Verbatim}{fontsize=\small,commandchars=\\\{\}}
\begin{document}
\begin{Highlighting}[]
make \OperatorTok{\&\&} run --all
\end{Highlighting}

\begin{Marked}
\OperatorTok{a} --b
\end{Marked}
\end{document}
";
    let events = parse_ok(&client, source, options(pb::MarkupFormat::Latex)).await;
    assert_eq!(paragraphs(&events), ["make && run --all", "a --b"]);
}

#[tokio::test]
async fn inline_code_between_any_signs_is_as_written() {
    let events = body(
        r"\mintinline[bgcolor=x]{c}|if (a && b) x--;| and \mintinline{c}{y--}.

\path|/a--b&c|, \nolinkurl!http://e.org/?a=1&b=2--3! and \url|http://e.org/a%20b--c|.

\Verb|p && q--| and \Verb[fontsize=\small]+r--+.

\MakeShortVerb{\|}Now |s && t--| but\DeleteShortVerb{\|} | u | is text.

\begin{tabular}{ll}\Verb|v & w--| & x\end{tabular}",
    )
    .await;
    assert_eq!(
        paragraphs(&events),
        [
            "if (a && b) x--; and y--.",
            "/a--b&c, http://e.org/?a=1&b=2--3 and http://e.org/a%20b--c.",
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
