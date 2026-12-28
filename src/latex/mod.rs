// SPDX-License-Identifier: Apache-2.0

//! The LaTeX fold: a hand-rolled, tolerant LaTeX reader (pylatexenc has no
//! Rust counterpart, so the node model is built here) mapping the
//! constructs below onto the shared block vocabulary.
//!
//! Shape of the mapping:
//!
//! - The preamble is skipped: the body is `\begin{document}` ..
//!   `\end{document}`, or the whole input when the environment is absent.
//!   `\title` / `\author` / `\date` found in the preamble still surface —
//!   the title as `MarkupInfo.title` and a `BLOCK_LABEL_TITLE` block,
//!   author and date as paragraphs with their macro name as `role`.
//! - `\section` / `\subsection` / `\subsubsection` (and `\part`,
//!   `\chapter`, `\paragraph`, `\subparagraph`) ladder onto
//!   `BLOCK_LABEL_SECTION_HEADER` with a fixed level table
//!   (part/chapter/section 1 through subparagraph 5).
//! - Text runs split into paragraphs at blank lines; inline commands
//!   flatten to their text and leave the run they covered: `\textbf`,
//!   `\emph` and their siblings as styles, `\cite`/`\ref`/`\eqref` as
//!   typed references to their key, `\href{u}{t}` and `\url{u}` as links,
//!   `$..$` as a math run keeping its TeX, `~` as a space, escaped
//!   characters as themselves; `%` comments are stripped with `\%`
//!   respected. `\pageref`, `\cref`, `\citealt` and their siblings keep
//!   the same typed key runs as `\cite` and `\ref`. Spacing macros such
//!   as `\hspace`, `\linebreak` and `\par` leave a word break so adjacent
//!   words never join.
//! - `itemize` / `enumerate` / `description` nest; every flushed run
//!   inside an item is a `BLOCK_LABEL_LIST_ITEM`, `enumerated` for
//!   `enumerate`, a `description` term prefixed `term: `. An `enumerate`
//!   that starts at 1 keeps an empty marker; `start=N`, `resume`,
//!   `resume=series` and `\setcounter{enumi}{N}` write the printed number
//!   onto `marker`.
//! - `tabular`, `tabularx`, `longtable` and their siblings become table
//!   events: the preamble (`{|l|c|p{5cm}|}`) is the table's column
//!   geometry, `&` splits cells,
//!   `\\` ends rows, rule macros (`\hline`, `\toprule`, ...) and color
//!   macros (`\cellcolor`, `\rowcolor`, ...) are dropped, `\multicolumn`
//!   carries `column_span` and `\multirow` `row_span`. `tabular*` consumes
//!   its `{width}` (and optional `[pos]`) before the column spec. The empty
//!   cells under a `\multirow` are not cells. A `longtable` is read as its
//!   first page prints it.
//! - `verbatim` / `lstlisting` / `minted` and the other code environments,
//!   those the document declares included, keep their body verbatim as
//!   `BLOCK_LABEL_CODE` (a `[language=x]` option declares the language);
//!   `tikzpicture` keeps its source as code declared `tikz`.
//! - `equation` and its display-math family, `$$..$$` and `\[..\]` are
//!   `BLOCK_LABEL_FORMULA`, verbatim in their environment (alignment is in
//!   its name) with `\label{...}` lifted out into the
//!   block's `anchor_id`, which is what an `\eqref` resolves to; `$..$`
//!   stays inline in the enclosing text as a math run.
//! - `\includegraphics` is an `ImageBlock` with the path verbatim; a
//!   `\footnote` leaves a marker run where it interrupted the paragraph,
//!   pointing at the anchor its body carries.
//! - A `\label` anchors the block it follows (a heading, a caption) or the
//!   paragraph it sits inside. Inside a `figure` or `table` float it
//!   anchors the float itself: the picture or the table, because that is
//!   what a `\ref` to a figure means. A caption keeps a label only when its
//!   picture has another.
//! - A `\caption` goes to the first picture or table of its float, each of
//!   several to the one it stands at, and the caption of a sub-figure to its
//!   own picture (see `float.rs`).
//! - `quote` / `quotation` / `verse` paragraphs are `BLOCK_LABEL_QUOTE`;
//!   `abstract` opens a level-1 `Abstract` header with `role: "abstract"`;
//!   theorem environments and `proof` lead with a formatted paragraph
//!   (`Theorem.` bold, `Proof.` italic) that keeps an optional note;
//!   `thebibliography` becomes a `References` header plus one list item
//!   per `\bibitem`, the key its `anchor_id` rather than a prefix on its
//!   text.
//! - An unknown environment is descended into and flattened, with one
//!   aggregated `WARNING_CODE_UNMAPPED_CONSTRUCT` per environment name —
//!   tolerance, made visible.
//!
//! Custom `\newcommand`, `\renewcommand`, `\providecommand` (0 to 9
//! arguments with optional `#1` default) and zero-argument `\def` macros
//! expand with cycle and byte-budget guards; delimited `\def` forms remain
//! unexpanded (see `docs/design.md`).
//!
//! Accent macros (`\"o`, `\c{c}`) become the accented letter, composed
//! to one code point where Unicode has one, and the symbol macros of the
//! LaTeX kernel (`\ss`, `\o`, `\S`, `\ldots`) become their characters.
//! `siunitx` quantities keep their numbers and units: `\SI{5}{\milli\gram}`
//! is `5 mg`. A macro the reader has no mapping for keeps its argument
//! text, loses its command, and is named in one aggregated
//! `WARNING_CODE_UNMAPPED_CONSTRUCT` per macro name.

use std::collections::{HashMap, HashSet};

use crate::parse::{Block, Emitter, ParseError};
use crate::proto::v1 as pb;

mod flatten;
mod float;
mod macros;
mod parser;
mod shows;
mod siunitx;
mod table;
#[cfg(test)]
mod tests;
mod vocab;
mod walk;

use flatten::flatten_nodes;
use macros::{
    MAX_UNMAPPED_NAME_LEN, MAX_UNMAPPED_NAMES, Macros, collect_newcommands, collect_theorems,
    inline_delimiters,
};
use parser::{Node, Parser};
use siunitx::declared_units;
use table::collect_column_types;
use vocab::front_matter_role;
use walk::{Ctx, Walk};

/// How deep `{..}` groups and environments may nest before the reader
/// stops building structure and keeps the rest of a group as text.
pub const MAX_NESTING: usize = 128;

/// The longest environment name [`Parser::peek_end_name`] looks for.
const MAX_ENV_NAME: usize = 128;

/// How many reader steps pass between cancellation checks.
const CANCEL_STRIDE: u32 = 4096;

/// Map one LaTeX document.
///
/// # Errors
///
/// [`ParseError::Invalid`] for empty input (docling's own validity rule)
/// and [`ParseError::ConsumerGone`] when the client stopped reading.
/// Everything else is read tolerantly, as docling reads it.
pub fn fold(text: &str, emitter: &mut Emitter<'_>) -> Result<(), ParseError> {
    if text.trim().is_empty() {
        return Err(ParseError::Invalid(
            "empty LaTeX input; a LaTeX document has at least some text".to_owned(),
        ));
    }
    let mut definitions = HashMap::new();
    let mut opaque = HashSet::new();
    collect_newcommands(text, &mut definitions, &mut opaque);

    // Only the body: the preamble holds the definitions themselves.
    let start = text.find("\\begin{document}").unwrap_or(0);
    let inlined = inline_delimiters(text, &text[start..], &definitions)
        .map(|body| format!("{}{body}", &text[..start]));
    let input_len = text.len();
    let text = inlined.as_deref().unwrap_or(text);

    let mut parser = Parser::with_custom(text, emitter.cancel().clone(), &definitions);
    let nodes = parser.nodes(None);
    if let Some(error) = parser.cancelled.take() {
        return Err(error);
    }
    emitter.warn_n(
        pb::WarningCode::UnmappedConstruct,
        &format!("groups nested deeper than {MAX_NESTING} levels read as plain text"),
        parser.flattened,
    );

    let mut macros = Macros::with_opaque(definitions, opaque, input_len);
    macros.theorems = collect_theorems(text);
    macros.columns = collect_column_types(text);
    macros.declared_units = declared_units(text);

    // Preamble metadata surfaces even though the preamble is skipped.
    let mut title = None;
    let mut front = Vec::new();
    let mut date = None;
    let abstracts = preamble_abstracts(&nodes);
    scan_metadata(&nodes, &macros, &mut title, &mut front, &mut date);

    emitter.info(title.clone(), HashMap::new())?;

    let doc_body = find_document(&nodes);
    let mut walk = Walk {
        emitter,
        macros,
        title_taken: false,
        pending_anchor: None,
        floats: Vec::new(),
        enumerate_depth: 0,
        enumerate_last: [0; 4],
        enumerate_series: HashMap::new(),
    };
    if doc_body.is_some() {
        if let Some(text) = title {
            walk.title_taken = true;
            walk.emitter.text_block(Block {
                label: pb::BlockLabel::Title,
                text,
                ..Block::default()
            })?;
        }
        for (role, opt, nodes) in front {
            walk.front_matter(role, opt, nodes)?;
        }
        if let Some(text) = date {
            walk.emitter.text_block(Block {
                label: pb::BlockLabel::Paragraph,
                role: "date".to_owned(),
                text,
                ..Block::default()
            })?;
        }
    }

    let ctx = Ctx::default();
    match doc_body {
        Some(body) => {
            walk.nodes(&abstracts, &ctx)?;
            walk.nodes(body, &ctx)?;
        }
        None => walk.nodes(&nodes, &ctx)?,
    }
    let starved = walk.macros.starved.get();
    walk.emitter.warn_n(
        pb::WarningCode::UnmappedConstruct,
        "\\newcommand expansion budget exhausted; later uses were left unexpanded",
        starved,
    );
    let unmapped = walk.macros.unmapped.take();
    for (name, count) in &unmapped.names {
        walk.emitter.warn_n(
            pb::WarningCode::UnmappedConstruct,
            &format!(
                "macro `\\{}` has no mapping; the command was dropped and its argument text kept",
                name.escape_debug()
            ),
            *count,
        );
    }
    walk.emitter.warn_n(
        pb::WarningCode::UnmappedConstruct,
        &format!(
            "other macros have no mapping (more than {MAX_UNMAPPED_NAMES} distinct names, or a \
             name over {MAX_UNMAPPED_NAME_LEN} characters); the commands were dropped and their \
             argument text kept"
        ),
        unmapped.others,
    );
    Ok(())
}

/// The abstracts written before the document body begins, which
/// `\maketitle` prints in many classes.
fn preamble_abstracts(nodes: &[Node]) -> Vec<Node> {
    nodes
        .iter()
        .take_while(|node| !matches!(node, Node::Environment { name, .. } if name == "document"))
        .filter(|node| matches!(node, Node::Environment { name, .. } if name == "abstract"))
        .cloned()
        .collect()
}

/// The body of the `document` environment, wherever it nests.
fn find_document(nodes: &[Node]) -> Option<&Vec<Node>> {
    for node in nodes {
        match node {
            Node::Environment { name, body, .. } => {
                if name == "document" {
                    return Some(body);
                }
                if let Some(found) = find_document(body) {
                    return Some(found);
                }
            }
            Node::Group(inner) => {
                if let Some(found) = find_document(inner) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

/// `\title`, `\date`, the authors and the other front matter before the document body begins.
fn scan_metadata<'n>(
    nodes: &'n [Node],
    macros: &Macros,
    title: &mut Option<String>,
    front: &mut Vec<(&'n str, Option<&'n str>, &'n [Node])>,
    date: &mut Option<String>,
) {
    for node in nodes {
        match node {
            Node::Environment { name, .. } if name == "document" => return,
            Node::Macro {
                name, opt, args, ..
            } => match name.as_str() {
                "title" => {
                    if title.is_none()
                        && let Some(arg) = args.first()
                    {
                        let text = flatten_nodes(arg, macros);
                        if !text.is_empty() {
                            *title = Some(text);
                        }
                    }
                }
                _ if name == "author" || front_matter_role(name).is_some() => {
                    if macros.overrides(name) {
                        continue;
                    }
                    if let Some(arg) = args.first() {
                        let role = front_matter_role(name).unwrap_or("author");
                        front.push((role, opt.as_deref(), arg.as_slice()));
                    }
                }
                "date" => {
                    if date.is_none()
                        && let Some(arg) = args.first()
                    {
                        let text = flatten_nodes(arg, macros);
                        if !text.is_empty() {
                            *date = Some(text);
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
}
