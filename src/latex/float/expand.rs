// SPDX-License-Identifier: Apache-2.0

//! The body of a float with the macros of the document written out.
//!
//! A macro can make the picture, the caption, the label, or any of them
//! together, and which caption is whose shows only in the text it stands
//! for. The outermost float writes its body out once, so no float inside it
//! has to again.

use crate::latex::macros::Macros;
use crate::latex::parser::{CODE_WITH_COMMANDS, Node};
use crate::latex::shows::Shows;
use crate::latex::vocab::{SUB_FLOATS, TABULAR_ENVS, box_spec};

/// A copy of `nodes` in which the calls of document macros that the walk
/// would come by are what they stand for.
pub(super) fn written_out(nodes: &[Node], macros: &Macros) -> Vec<Node> {
    write_out(nodes.to_vec(), macros)
}

fn write_out(nodes: Vec<Node>, macros: &Macros) -> Vec<Node> {
    if !Shows::any(&nodes, Shows::CUSTOM) {
        return nodes;
    }
    macros.level.set(macros.level.get() + 1);
    let mut out = Vec::with_capacity(nodes.len());
    for mut node in nodes {
        match &mut node {
            Node::Macro { name, raw_args, .. } if macros.overrides(name) => {
                // One that is not expanded, inside itself or past the
                // budget, prints nothing in the walk either.
                if let Some(expanded) = macros.enter_expansion(name, raw_args) {
                    let inner = macros.parse_expansion(&expanded);
                    out.append(&mut write_out(inner, macros));
                    macros.exit_expansion(name);
                }
                continue;
            }
            Node::Macro {
                name, args, shows, ..
            } => {
                if shows.has(Shows::CUSTOM)
                    && (box_spec(name).is_some() || SUB_FLOATS.contains(&name.as_str()))
                {
                    for arg in args.iter_mut() {
                        *arg = write_out(std::mem::take(arg), macros);
                    }
                    *shows = Shows::in_macro(name, args);
                }
                *shows = shows.without(Shows::CUSTOM);
            }
            Node::Environment {
                name, body, shows, ..
            } => {
                // The table reads its own cells.
                let is_table = TABULAR_ENVS.contains(&name.trim_end_matches('*'));
                if shows.has(Shows::CUSTOM) && !is_table {
                    let is_code = name == CODE_WITH_COMMANDS;
                    let outer = macros.literal.replace(macros.literal.get() || is_code);
                    *body = write_out(std::mem::take(body), macros);
                    macros.literal.set(outer);
                    *shows = Shows::in_environment(name, body);
                }
                *shows = shows.without(Shows::CUSTOM);
            }
            Node::Group(inner) => *inner = write_out(std::mem::take(inner), macros),
            Node::Text(_) | Node::Cells(_) | Node::Math { .. } => {}
        }
        out.push(node);
    }
    macros.level.set(macros.level.get() - 1);
    out
}
