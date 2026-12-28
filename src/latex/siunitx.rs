// SPDX-License-Identifier: Apache-2.0

//! Plain text for the quantities and units of the siunitx package.

use std::collections::HashMap;

use super::flatten::flatten_nodes_at;
use super::macros::{Macros, scan_balanced_brace, skip_ws_and_comments, strip_latex_comments};
use super::parser::Node;

/// Quantity macros and how many braced arguments they take.
pub(super) fn quantity_args(name: &str) -> Option<usize> {
    Some(match name {
        "si" | "unit" | "num" | "ang" | "numlist" => 1,
        "SI" | "qty" | "SIlist" | "qtylist" | "numrange" => 2,
        "SIrange" | "qtyrange" => 3,
        _ => return None,
    })
}

const PREFIXES: &[(&str, &str)] = &[
    ("atto", "a"),
    ("femto", "f"),
    ("pico", "p"),
    ("nano", "n"),
    ("micro", "µ"),
    ("milli", "m"),
    ("centi", "c"),
    ("deci", "d"),
    ("deca", "da"),
    ("deka", "da"),
    ("hecto", "h"),
    ("kilo", "k"),
    ("mega", "M"),
    ("giga", "G"),
    ("tera", "T"),
    ("peta", "P"),
    ("exa", "E"),
    ("kibi", "Ki"),
    ("mebi", "Mi"),
    ("gibi", "Gi"),
    ("tebi", "Ti"),
];

const UNITS: &[(&str, &str)] = &[
    ("ampere", "A"),
    ("angstrom", "Å"),
    ("arcminute", "′"),
    ("arcsecond", "″"),
    ("astronomicalunit", "au"),
    ("atomicmassunit", "u"),
    ("barn", "b"),
    ("becquerel", "Bq"),
    ("bel", "B"),
    ("bit", "bit"),
    ("byte", "B"),
    ("candela", "cd"),
    ("celsius", "°C"),
    ("coulomb", "C"),
    ("dalton", "Da"),
    ("day", "d"),
    ("decibel", "dB"),
    ("degree", "°"),
    ("degreeCelsius", "°C"),
    ("electronvolt", "eV"),
    ("farad", "F"),
    ("gram", "g"),
    ("gray", "Gy"),
    ("hectare", "ha"),
    ("henry", "H"),
    ("hertz", "Hz"),
    ("hour", "h"),
    ("joule", "J"),
    ("katal", "kat"),
    ("kelvin", "K"),
    ("kilogram", "kg"),
    ("knot", "kn"),
    ("liter", "L"),
    ("litre", "L"),
    ("lumen", "lm"),
    ("lux", "lx"),
    ("meter", "m"),
    ("metre", "m"),
    ("minute", "min"),
    ("mole", "mol"),
    ("nauticalmile", "M"),
    ("neper", "Np"),
    ("newton", "N"),
    ("ohm", "Ω"),
    ("pascal", "Pa"),
    ("percent", "%"),
    ("radian", "rad"),
    ("second", "s"),
    ("siemens", "S"),
    ("sievert", "Sv"),
    ("steradian", "sr"),
    ("tesla", "T"),
    ("tonne", "t"),
    ("volt", "V"),
    ("watt", "W"),
    ("weber", "Wb"),
    ("degC", "°C"),
    ("uA", "µA"),
    ("uF", "µF"),
    ("ug", "µg"),
    ("uJ", "µJ"),
    ("ul", "µL"),
    ("uL", "µL"),
    ("um", "µm"),
    ("umol", "µmol"),
    ("us", "µs"),
    ("uV", "µV"),
    ("uW", "µW"),
];

const FORMATTING: &[&str] = &["text", "textrm", "mathrm", "rm"];

fn prefix(name: &str) -> Option<&'static str> {
    PREFIXES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, symbol)| *symbol)
}

fn unit_symbol(name: &str) -> Option<&'static str> {
    UNITS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, symbol)| *symbol)
}

/// The definitions of the units a document adds with `\DeclareSIUnit`.
pub(super) fn declared_units(source: &str) -> HashMap<String, String> {
    let source = strip_latex_comments(source);
    let mut units = HashMap::new();
    let mut rest = source.as_str();
    while let Some(hit) = rest.find("\\DeclareSIUnit") {
        rest = &rest[hit + "\\DeclareSIUnit".len()..];
        if rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        let mut after = skip_ws_and_comments(rest);
        if after.starts_with('[') {
            let Some(end) = skip_bracket(after) else {
                continue;
            };
            after = skip_ws_and_comments(end);
        }
        let (name, tail) = if let Some(braced) = after.strip_prefix('{') {
            let Some(close) = braced.find('}') else {
                continue;
            };
            let inner = skip_ws_and_comments(&braced[..close]);
            let Some(name) = inner.strip_prefix('\\') else {
                continue;
            };
            (name.trim(), skip_ws_and_comments(&braced[close + 1..]))
        } else if let Some(unescaped) = after.strip_prefix('\\') {
            let letters = unescaped
                .chars()
                .take_while(char::is_ascii_alphabetic)
                .count();
            if letters == 0 {
                continue;
            }
            (
                &unescaped[..letters],
                skip_ws_and_comments(&unescaped[letters..]),
            )
        } else {
            continue;
        };
        if name.is_empty() || !tail.starts_with('{') {
            continue;
        }
        let Some((definition, after_body)) = scan_balanced_brace(tail) else {
            break;
        };
        units.insert(name.to_owned(), definition.to_owned());
        rest = after_body;
    }
    units
}

fn skip_bracket(rest: &str) -> Option<&str> {
    let inner = rest.strip_prefix('[')?;
    let close = inner.find(']')?;
    Some(&inner[close + 1..])
}

/// The text of a siunitx quantity, unit, number, range, list or angle.
pub(super) fn quantity_text(
    name: &str,
    opt: Option<&str>,
    args: &[Vec<Node>],
    macros: &Macros,
    depth: usize,
) -> String {
    let needed = quantity_args(name).unwrap_or(0);
    if args.len() < needed {
        return args
            .iter()
            .map(|arg| flatten_nodes_at(arg, macros, depth))
            .collect::<Vec<_>>()
            .join(" ");
    }
    match name {
        "num" => flatten_nodes_at(&args[0], macros, depth).trim().to_owned(),
        "numrange" => join_range(
            flatten_nodes_at(&args[0], macros, depth).trim(),
            flatten_nodes_at(&args[1], macros, depth).trim(),
        ),
        "numlist" => join_list(&split_list(&flatten_nodes_at(&args[0], macros, depth))),
        "ang" => angle_text(&flatten_nodes_at(&args[0], macros, depth)),
        "si" | "unit" => {
            let mut numbers = Vec::new();
            if name == "unit"
                && let Some(option) = opt.map(str::trim).filter(|text| !text.is_empty())
                && !option.starts_with(|c: char| c.is_ascii_alphabetic())
            {
                numbers.push(option.to_owned());
            }
            format_quantities(
                &numbers,
                &unit_from_nodes(&args[0], macros, depth),
                false,
                false,
            )
        }
        "SI" | "qty" => format_quantities(
            &[flatten_nodes_at(&args[0], macros, depth)],
            &unit_from_nodes(&args[1], macros, depth),
            false,
            false,
        ),
        "SIrange" | "qtyrange" => format_quantities(
            &[
                flatten_nodes_at(&args[0], macros, depth),
                flatten_nodes_at(&args[1], macros, depth),
            ],
            &unit_from_nodes(&args[2], macros, depth),
            true,
            false,
        ),
        "SIlist" | "qtylist" => format_quantities(
            &split_list(&flatten_nodes_at(&args[0], macros, depth)),
            &unit_from_nodes(&args[1], macros, depth),
            false,
            true,
        ),
        _ => String::new(),
    }
}

fn split_list(text: &str) -> Vec<String> {
    text.split(';')
        .map(|part| part.trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect()
}

fn join_range(start: &str, end: &str) -> String {
    format!("{start} to {end}")
}

fn join_list(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn angle_text(text: &str) -> String {
    let parts = split_list(text);
    match parts.as_slice() {
        [] => String::new(),
        [degrees] => format!("{degrees}°"),
        [degrees, minutes] => format!("{degrees}°{minutes}′"),
        [degrees, minutes, seconds, ..] => format!("{degrees}°{minutes}′{seconds}″"),
    }
}

fn format_quantities(numbers: &[String], unit: &str, range: bool, list: bool) -> String {
    if numbers.is_empty() {
        return unit.to_owned();
    }
    let quantities: Vec<String> = numbers
        .iter()
        .map(|number| {
            let number = number.trim();
            if unit.is_empty() {
                number.to_owned()
            } else if number.is_empty() {
                unit.to_owned()
            } else {
                format!("{number} {unit}")
            }
        })
        .collect();
    if list {
        join_list(&quantities)
    } else if range {
        match quantities.as_slice() {
            [start, end] => join_range(start, end),
            _ => quantities.join(" to "),
        }
    } else {
        quantities.join(" ")
    }
}

fn unit_from_nodes(nodes: &[Node], macros: &Macros, depth: usize) -> String {
    if has_math(nodes) {
        return flatten_keeping_math(nodes, macros);
    }
    let mut walk = UnitWalk {
        text: String::new(),
        next_separator: "",
        next_power: String::new(),
        macros,
        depth,
        declared_depth: 0,
    };
    walk.nodes(nodes);
    walk.text
}

fn has_math(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Math { .. } => true,
        Node::Group(inner) => has_math(inner),
        Node::Macro { args, .. } => args.iter().any(|arg| has_math(arg)),
        Node::Environment { body, .. } => has_math(body),
        _ => false,
    })
}

fn flatten_keeping_math(nodes: &[Node], macros: &Macros) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(text) | Node::Cells(text) => out.push_str(text),
            Node::Group(inner) => out.push_str(&flatten_keeping_math(inner, macros)),
            Node::Math { text, display } => {
                if *display {
                    out.push_str("$$");
                    out.push_str(text);
                    out.push_str("$$");
                } else {
                    out.push('$');
                    out.push_str(text);
                    out.push('$');
                }
            }
            Node::Macro {
                name,
                args,
                raw_args,
                ..
            } => {
                if macros.defs.contains_key(name)
                    && let Some((expanded, _guard)) = macros.try_expand(name, raw_args)
                {
                    let expanded = macros.parse_expansion(&expanded);
                    out.push_str(&flatten_keeping_math(&expanded, macros));
                } else if FORMATTING.contains(&name.as_str()) {
                    if let Some(arg) = args.first() {
                        out.push_str(&flatten_keeping_math(arg, macros));
                    }
                } else {
                    out.push('\\');
                    out.push_str(name);
                    for arg in args {
                        out.push('{');
                        out.push_str(&flatten_keeping_math(arg, macros));
                        out.push('}');
                    }
                }
            }
            Node::Environment { raw, body, .. } => {
                if raw.is_empty() {
                    out.push_str(&flatten_keeping_math(body, macros));
                } else {
                    out.push_str(raw);
                }
            }
        }
    }
    out
}

struct UnitWalk<'a> {
    text: String,
    next_separator: &'static str,
    next_power: String,
    macros: &'a Macros,
    depth: usize,
    declared_depth: usize,
}

impl UnitWalk<'_> {
    fn nodes(&mut self, nodes: &[Node]) {
        let mut index = 0;
        while index < nodes.len() {
            index += self.node(nodes, index);
        }
    }

    fn node(&mut self, nodes: &[Node], index: usize) -> usize {
        match &nodes[index] {
            Node::Text(text) | Node::Cells(text) => {
                self.literal(text);
                1
            }
            Node::Group(inner) => {
                self.nodes(inner);
                1
            }
            Node::Math { text, .. } => {
                self.push_unit(text);
                1
            }
            Node::Environment { body, raw, .. } => {
                if body.is_empty() {
                    self.literal(raw);
                } else {
                    self.nodes(body);
                }
                1
            }
            Node::Macro {
                name,
                args,
                raw_args,
                ..
            } => self.macro_node(name, args, raw_args, nodes, index),
        }
    }

    fn macro_node(
        &mut self,
        name: &str,
        args: &[Vec<Node>],
        raw_args: &[String],
        nodes: &[Node],
        index: usize,
    ) -> usize {
        if self.macros.overrides(name) || self.macros.defs.contains_key(name) {
            if let Some((expanded, _guard)) = self.macros.try_expand(name, raw_args) {
                let expanded = self.macros.parse_expansion(&expanded);
                self.nodes(&expanded);
            }
            for arg in args {
                self.nodes(arg);
            }
            return 1;
        }
        if FORMATTING.contains(&name) {
            if let Some(arg) = args.first() {
                self.nodes(arg);
                return 1;
            }
            if let Some(Node::Group(inner)) = nodes.get(index + 1) {
                self.nodes(inner);
                return 2;
            }
            return 1;
        }
        if name == "per" {
            self.next_separator = "/";
            return 1;
        }
        if name == "tothe" {
            self.text.push('^');
            self.next_separator = "";
            if let Some(arg) = args.first() {
                self.literal(&flatten_nodes_at(arg, self.macros, self.depth));
                return 1;
            }
            if let Some(Node::Group(inner)) = nodes.get(index + 1) {
                self.literal(&flatten_nodes_at(inner, self.macros, self.depth));
                return 2;
            }
            return 1;
        }
        if name == "of" {
            self.next_separator = " of ";
            if let Some(arg) = args.first() {
                let of = unit_from_nodes(arg, self.macros, self.depth);
                self.push_unit(&of);
                return 1;
            }
            if let Some(Node::Group(inner)) = nodes.get(index + 1) {
                let of = unit_from_nodes(inner, self.macros, self.depth);
                self.push_unit(&of);
                return 2;
            }
            return 1;
        }
        if name == "square" {
            self.next_power = "^2".to_owned();
            return 1;
        }
        if name == "cubic" {
            self.next_power = "^3".to_owned();
            return 1;
        }
        if name == "squared" {
            self.text.push_str("^2");
            return 1;
        }
        if name == "cubed" {
            self.text.push_str("^3");
            return 1;
        }
        if let Some(symbol) = prefix(name) {
            self.text.push_str(self.next_separator);
            self.text.push_str(symbol);
            self.next_separator = "";
            return 1;
        }
        if let Some(definition) = self.macros.declared_units.get(name).cloned()
            && self.declared_depth < 4
        {
            self.declared_depth += 1;
            let parsed = self.macros.parse(&definition);
            self.nodes(&parsed);
            self.declared_depth -= 1;
            return 1;
        }
        if let Some(symbol) = unit_symbol(name) {
            self.push_unit(symbol);
            return 1;
        }
        // An unknown unit keeps its macro name, as Docling does.
        self.push_unit(name);
        if let Some(arg) = args.first() {
            self.nodes(arg);
        }
        1
    }

    fn literal(&mut self, text: &str) {
        let mut rest = text;
        while !rest.is_empty() {
            rest = rest.trim_start();
            if rest.is_empty() {
                break;
            }
            if let Some(after) = rest.strip_prefix('/') {
                self.next_separator = "/";
                rest = after;
                continue;
            }
            if let Some(after) = rest.strip_prefix('^') {
                self.text.push('^');
                rest = after;
                if let Some(inner) = rest.strip_prefix('{') {
                    if let Some(close) = inner.find('}') {
                        self.text.push_str(&inner[..close]);
                        rest = &inner[close + 1..];
                    }
                } else {
                    let taken = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .count();
                    self.text.push_str(&rest[..taken]);
                    rest = &rest[taken..];
                }
                continue;
            }
            let taken = rest
                .find(['/', '^', ' ', '\t', '\n', '~'])
                .unwrap_or(rest.len());
            if taken == 0 {
                rest = &rest[rest.chars().next().map_or(0, char::len_utf8)..];
                continue;
            }
            self.push_unit(&rest[..taken]);
            rest = &rest[taken..];
        }
    }

    fn push_unit(&mut self, symbol: &str) {
        if symbol.is_empty() {
            return;
        }
        if self.text.ends_with('_') || self.text.ends_with('^') {
            self.text.push_str(symbol);
        } else {
            self.text.push_str(self.next_separator);
            self.text.push_str(symbol);
        }
        self.text.push_str(&self.next_power);
        self.next_separator = " ";
        self.next_power.clear();
    }
}
