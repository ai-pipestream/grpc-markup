// SPDX-License-Identifier: Apache-2.0

//! The parts of an HTML page its own markup keeps off the page: the
//! `hidden` attribute and the inline `display` and `visibility`
//! declarations, read the way CSS reads them.
//!
//! `display: none` takes a whole subtree away. `visibility: hidden` is
//! inherited, so a descendant can be visible again, and it leaves the box in
//! place: a hidden cell keeps its column, only its content goes. Style
//! sheets are not read.

use cssparser::{Delimiter, ParseError, Parser, Token};
use html5ever::ns;
use scraper::node::{Node, Text};
use scraper::{ElementRef, Html};

use super::{SKIPPED, own_pictures};
use crate::html_pictures::VECTOR_CONTENT;

/// What [`drop_hidden`] did to a page.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Hidden {
    /// The outermost hidden elements that held text or a picture, all of
    /// it left out.
    pub(super) elements: u64,
    /// The `html`, `head` and `body` elements declared hidden, which are read
    /// as if they were not: a page often hides itself until its script has run,
    /// and an empty parse would lose the document.
    pub(super) page: u64,
}

/// One node to visit, and what it inherits.
#[derive(Clone, Copy)]
struct Visit<'d> {
    node: ego_tree::NodeRef<'d, Node>,
    /// The hidden region the node is in, by index, when it is not visible.
    region: Option<usize>,
    /// The innermost hidden table around the node, by index.
    table: Option<usize>,
}

/// A hidden table, kept as a grid only when something in it is visible.
struct HiddenTable {
    id: ego_tree::NodeId,
    outer: Option<usize>,
    shows_content: bool,
}

/// Detach everything the page declares hidden.
pub(super) fn drop_hidden(html: &mut Html) -> Hidden {
    let mut found = Hidden::default();
    // Most pages declare nothing, and then there is nothing to walk for.
    let declares = |node: &Node| {
        matches!(node, Node::Element(element)
            if element.attrs().any(|(name, _)| matches!(name, "style" | "hidden")))
    };
    if !html.tree.values().any(declares) {
        return found;
    }
    let mut detach = Vec::new();
    // Pictures and tables that keep their place: a space stands for each, or
    // the words on both sides of it would become one.
    let mut blank = Vec::new();
    // Per `visibility: hidden` region: whether anything in it was left out.
    let mut regions: Vec<bool> = Vec::new();
    let mut tables: Vec<HiddenTable> = Vec::new();
    let mut stack = vec![Visit {
        node: html.tree.root(),
        region: None,
        table: None,
    }];
    while let Some(mut visit) = stack.pop() {
        let mut is_content =
            matches!(visit.node.value(), Node::Text(text) if !text.trim().is_empty());
        let mut is_leaf = false;
        if let Some(element) = ElementRef::wrap(visit.node) {
            let name = element.value().name();
            let style = Style::of(&element);
            if matches!(name, "html" | "head" | "body") {
                found.page += u64::from(style.removes_box || style.visible == Some(false));
            }
            // What is skipped anyway is reported as skipped, hidden or not.
            if SKIPPED.contains(&name) {
                continue;
            }
            if matches!(name, "html" | "body") {
                // Read as shown.
            } else if style.removes_box {
                let left_out = holds_content(&element);
                match visit.region {
                    Some(region) => regions[region] |= left_out,
                    None => found.elements += u64::from(left_out),
                }
                detach.push(visit.node.id());
                continue;
            } else {
                match style.visible {
                    Some(true) => visit.region = None,
                    Some(false) if visit.region.is_none() => {
                        visit.region = Some(regions.len());
                        regions.push(false);
                    }
                    Some(false) | None => {}
                }
            }
            is_leaf = matches!(name, "img" | "svg" | "object" | "embed" | "hr");
            is_content = !own_pictures(&element).is_empty();
            if name == "svg" && is_content {
                let drawing = Drawing::of(&element, visit.region.is_none());
                if drawing.shown {
                    let left_out = !drawing.hidden_images.is_empty();
                    match visit.region.take() {
                        Some(region) => regions[region] |= left_out,
                        None => found.elements += u64::from(left_out),
                    }
                    detach.extend(drawing.hidden_images);
                } else if visit.region.is_none() {
                    found.elements += 1;
                    detach.push(visit.node.id());
                    continue;
                }
            }
            if name == "table" && visit.region.is_some() {
                tables.push(HiddenTable {
                    id: visit.node.id(),
                    outer: visit.table,
                    shows_content: false,
                });
                visit.table = Some(tables.len() - 1);
            }
        }
        if let Some(region) = visit.region {
            regions[region] |= is_content;
            if is_leaf {
                blank.push(visit.node.id());
                continue;
            }
            if visit.node.value().is_text() {
                detach.push(visit.node.id());
                continue;
            }
        } else if is_content {
            // Each table is marked once, so this is linear in all.
            let mut table = visit.table;
            while let Some(at) = table.filter(|at| !tables[*at].shows_content) {
                tables[at].shows_content = true;
                table = tables[at].outer;
            }
        }
        // A drawing is one picture or none; it is not searched for others,
        // since each `<svg>` nested in it would be read again.
        if !is_leaf || !(is_content || element_is(&visit.node, "svg")) {
            stack.extend(visit.node.children().map(|node| Visit { node, ..visit }));
        }
    }
    found.elements += regions
        .iter()
        .map(|left_out| u64::from(*left_out))
        .sum::<u64>();
    blank.extend(
        tables
            .iter()
            .filter(|table| !table.shows_content)
            .map(|table| table.id),
    );
    for id in &blank {
        let mut node = html.tree.get_mut(*id).expect("a node of this tree");
        node.insert_before(Node::Text(Text { text: " ".into() }));
    }
    for id in detach.into_iter().chain(blank) {
        html.tree.get_mut(id).expect("a node of this tree").detach();
    }
    found
}

/// What of a drawing is on the page.
struct Drawing {
    /// Something in it is drawn.
    shown: bool,
    /// The `<image>`s in it that are not. What it draws itself keeps its own
    /// styles when it is written out as a picture.
    hidden_images: Vec<ego_tree::NodeId>,
}

impl Drawing {
    /// Read an `<svg>` that is itself `visible` or not.
    fn of(svg: &ElementRef<'_>, visible: bool) -> Self {
        let mut drawing = Self {
            shown: false,
            hidden_images: Vec::new(),
        };
        // Each node with its inherited visibility, and whether it has a box.
        let mut stack: Vec<_> = svg.child_elements().map(|el| (el, visible, true)).collect();
        while let Some((element, inherited, boxed)) = stack.pop() {
            let style = Style::of(&element);
            let visible = style.visible.unwrap_or(inherited);
            let boxed = boxed && !style.removes_box;
            let name = element.value().name();
            if name == "image" && !(visible && boxed) {
                drawing.hidden_images.push(element.id());
            } else if name == "image" || VECTOR_CONTENT.contains(&name) {
                drawing.shown |= visible && boxed;
            }
            stack.extend(element.child_elements().map(|el| (el, visible, boxed)));
        }
        drawing
    }
}

/// Whether a node is an element of this name.
fn element_is(node: &ego_tree::NodeRef<'_, Node>, name: &str) -> bool {
    matches!(node.value(), Node::Element(element) if element.name() == name)
}

/// Whether a subtree holds text or a picture the fold would have read.
fn holds_content(element: &ElementRef<'_>) -> bool {
    let mut stack = vec![**element];
    while let Some(node) = stack.pop() {
        match node.value() {
            Node::Text(text) if !text.trim().is_empty() => return true,
            Node::Element(_) => {
                let element = ElementRef::wrap(node).expect("an element node wraps");
                let name = element.value().name();
                if SKIPPED.contains(&name) {
                    continue;
                }
                if !own_pictures(&element).is_empty() {
                    return true;
                }
                if name != "svg" {
                    stack.extend(node.children());
                }
            }
            _ => {}
        }
    }
    false
}

/// What an element's own markup says about showing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Style {
    /// The element has no box: `display: none`, or `hidden` with no
    /// `display` over it.
    removes_box: bool,
    /// The `visibility` it declares; `None` inherits.
    visible: Option<bool>,
}

impl Style {
    fn of(element: &ElementRef<'_>) -> Self {
        let style = element.attr("style").unwrap_or_default();
        let (display, visibility) = declared(style);
        // `hidden="until-found"` is content a reader reaches by searching.
        // The attribute only sets a default an inline `display` replaces.
        // Only HTML has it: a drawing in the page is drawn all the same.
        let hidden = || {
            element
                .attr("hidden")
                .is_some_and(|value| !value.trim().eq_ignore_ascii_case("until-found"))
                && element.value().name.ns == ns!(html)
        };
        Self {
            removes_box: match display {
                Some(Display::None) => true,
                Some(Display::Box) => false,
                Some(Display::Default) | None => hidden(),
            },
            visible: visibility.flatten(),
        }
    }
}

/// A valid value of the `display` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Display {
    None,
    Box,
    /// `revert`: what the element has without the declaration.
    Default,
}

/// The winning `display` and `visibility` of an inline style: the last valid
/// declaration of each, an `!important` one before any other.
fn declared(style: &str) -> (Option<Display>, Option<Option<bool>>) {
    let mut display = Winner::default();
    let mut visibility = Winner::default();
    let mut parser = Parser::new(style);
    while !parser.is_exhausted() {
        // A declaration that does not parse is skipped, as CSS asks.
        let declaration: Result<_, ParseError<()>> =
            parser.parse_until_after(Delimiter::Semicolon, |parser| {
                let property = parser.expect_ident_cloned()?;
                parser.expect_colon()?;
                let mut words = Vec::new();
                let mut important = false;
                let watched = property.eq_ignore_ascii_case("display")
                    || property.eq_ignore_ascii_case("visibility");
                while let Ok(token) = parser.next() {
                    match token {
                        _ if !watched => {}
                        Token::Ident(word) => words.push(word.to_ascii_lowercase()),
                        // The value is only known where the variable is.
                        Token::Function(name) if name.eq_ignore_ascii_case("var") => {
                            words.push("var".to_owned());
                        }
                        Token::Delim('!') => {
                            parser.expect_ident_matching("important")?;
                            parser.expect_exhausted()?;
                            important = true;
                        }
                        _ => return Err(ParseError::custom(())),
                    }
                }
                Ok((property, words, important))
            });
        let Ok((property, words, important)) = declaration else {
            continue;
        };
        if property.eq_ignore_ascii_case("display") {
            display.offer(display_value(&words), important);
        } else if property.eq_ignore_ascii_case("visibility") {
            visibility.offer(visibility_value(&words), important);
        }
    }
    (display.value, visibility.value)
}

/// The declaration of one property that wins so far.
struct Winner<T> {
    value: Option<T>,
    important: bool,
}

impl<T> Default for Winner<T> {
    fn default() -> Self {
        Self {
            value: None,
            important: false,
        }
    }
}

impl<T> Winner<T> {
    /// Offer the next declaration; an invalid one has no value.
    fn offer(&mut self, value: Option<T>, important: bool) {
        if value.is_some() && (important || !self.important) {
            self.value = value;
            self.important = important;
        }
    }
}

/// The words a `display` value other than `none` is made of.
const DISPLAY_WORDS: &[&str] = &[
    "block",
    "inline",
    "run-in",
    "flow",
    "flow-root",
    "table",
    "flex",
    "grid",
    "grid-lanes",
    "ruby",
    "math",
    "list-item",
    "contents",
    "inline-block",
    "inline-table",
    "inline-flex",
    "inline-grid",
    "inline-grid-lanes",
    "table-row-group",
    "table-header-group",
    "table-footer-group",
    "table-row",
    "table-cell",
    "table-column-group",
    "table-column",
    "table-caption",
    "ruby-base",
    "ruby-text",
    "ruby-base-container",
    "ruby-text-container",
    "-webkit-box",
    "-webkit-inline-box",
    "-webkit-flex",
    "-webkit-inline-flex",
];

fn display_value(words: &[String]) -> Option<Display> {
    match words {
        [] => None,
        [word] => match word.as_str() {
            "none" => Some(Display::None),
            "revert" | "revert-layer" => Some(Display::Default),
            "initial" | "unset" | "inherit" | "var" => Some(Display::Box),
            word => DISPLAY_WORDS.contains(&word).then_some(Display::Box),
        },
        words => words
            .iter()
            .all(|word| DISPLAY_WORDS.contains(&word.as_str()))
            .then_some(Display::Box),
    }
}

/// `Some(None)` is a valid value that inherits.
fn visibility_value(words: &[String]) -> Option<Option<bool>> {
    let [word] = words else {
        return None;
    };
    match word.as_str() {
        "visible" | "initial" => Some(Some(true)),
        "hidden" | "collapse" => Some(Some(false)),
        "inherit" | "unset" | "revert" | "revert-layer" | "var" => Some(None),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_valid_declaration_wins_and_important_comes_first() {
        for (style, expected) in [
            ("display:none", Some(Display::None)),
            ("DISPLAY : None !important", Some(Display::None)),
            ("display:none; display:block", Some(Display::Box)),
            (
                "display:none !important; display:block",
                Some(Display::None),
            ),
            ("display:none; display:nonsense", Some(Display::None)),
            ("display:none; display:none none", Some(Display::None)),
            ("display:none; display:", Some(Display::None)),
            ("display:none; display:block !imp", Some(Display::None)),
            ("display:none; display:inline flow-root", Some(Display::Box)),
            ("display:none; display:var(--shown)", Some(Display::Box)),
            ("display:none; display:revert", Some(Display::Default)),
            ("/* display:none */ color:red", None),
            ("content:'; display:none'", None),
            ("background:url(data:image/png;display:none;base64,x)", None),
            ("color; display:none", Some(Display::None)),
            ("x:{display:none}", None),
        ] {
            assert_eq!(declared(style).0, expected, "{style}");
        }
    }

    #[test]
    fn visibility_can_be_set_inherited_or_invalid() {
        for (style, expected) in [
            ("visibility:hidden", Some(Some(false))),
            ("visibility:collapse", Some(Some(false))),
            ("visibility:hidden; visibility:visible", Some(Some(true))),
            ("visibility:hidden; visibility:inherit", Some(None)),
            ("visibility:hidden; visibility:none", Some(Some(false))),
            ("visibility:", None),
        ] {
            assert_eq!(declared(style).1, expected, "{style}");
        }
    }
}
