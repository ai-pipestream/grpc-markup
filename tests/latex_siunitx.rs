// SPDX-License-Identifier: Apache-2.0

//! Regression tests for Docling #6187: siunitx quantities keep their units.

mod common;

use common::latex::{body, paragraphs, rows};
use common::{client, options, parse_ok};
use grpc_markup::proto::v1 as pb;

/// A full document, so a preamble can declare units or redefine a name.
async fn document(preamble: &str, latex: &str) -> Vec<pb::ParseMarkupResponse> {
    let client = client().await;
    let source = format!(
        "\\documentclass{{article}}\n{preamble}\n\\begin{{document}}\n{latex}\n\\end{{document}}\n"
    );
    let options = pb::ParseOptions {
        emit_document: true,
        ..options(pb::MarkupFormat::Latex)
    };
    parse_ok(&client, &source, options).await
}

async fn text(latex: &str) -> String {
    paragraphs(&body(latex).await).join("\n")
}

async fn text_with(preamble: &str, latex: &str) -> String {
    paragraphs(&document(preamble, latex).await).join("\n")
}

#[tokio::test]
async fn issue_6187_siunitx_quantities_keep_their_units() {
    let cases = [
        (r"\SI{5}{\milli\gram}", "5 mg"),
        (r"\qty{5}{\gram}", "5 g"),
        (r"\SI{4}{kg}", "4 kg"),
        (r"\SI[per-mode=symbol]{5}{\metre\per\second}", "5 m/s"),
        (r"\SI{5 \pm 1}{\percent}", "5 ± 1 %"),
        (r"\SIrange{1}{2}{\metre}", "1 m to 2 m"),
        (r"\qtyrange{1}{2}{\metre}", "1 m to 2 m"),
        (r"\qtylist{1;2;3}{\second}", "1 s, 2 s and 3 s"),
        (r"\SIlist{1;2}{\metre}", "1 m and 2 m"),
        (r"\SI{5}{\milli\barn}", "5 mb"),
        (r"\SI{5}{\um}", "5 µm"),
        (r"\qty{2}{V_{pp}}", "2 V_pp"),
        (r"\si{\kilo\gram\metre\per\second\squared}", "kg m/s^2"),
        (r"\unit{\per\cubic\centi\metre}", "/cm^3"),
        (r"\unit{\metre\tothe{4}}", "m^4"),
        (r"\qty{1}{\gram\of{water}}", "1 g of water"),
        (r"\unit[detect-all]{\metre}", "m"),
        (r"\qty{2}{\bar}", "2 bar"),
        (r"\SI{5}{\text{kg}}", "5 kg"),
        (r"\SI{5}{\mathrm{m}^{2}/s}", "5 m^2/s"),
        (r"\textbf{\SI{5}{\milli\gram}}", "5 mg"),
        (r"a \SI{5}{$\mu$m} gap", r"a 5 $\mu$m gap"),
        (r"\num{1.5e-3}", "1.5e-3"),
        (r"\numrange{1}{2}", "1 to 2"),
        (r"\numlist{1;2;3}", "1, 2 and 3"),
        (r"\ang{10}", "10°"),
        (r"\ang{1;2;3}", "1°2′3″"),
        (
            r"\qty{5}{\kilo\meter\per\hour} and \si{\mega\hertz}",
            "5 km/h and MHz",
        ),
        (
            r"\SI{3}{\milli\volt} \qty{2}{\watt} \si{\ampere} \unit{\kelvin} \qty{0}{\celsius}",
            "3 mV 2 W A K 0 °C",
        ),
        (
            r"\si{\nano\second} \si{\micro\gram} \si{\square\metre}",
            "ns µg m^2",
        ),
    ];
    for (latex, expected) in cases {
        assert_eq!(text(latex).await, expected, "{latex}");
    }
}

#[tokio::test]
async fn issue_6187_siunitx_units_stay_in_table_cells() {
    let events =
        body(r"\begin{tabular}{ll} A & \SI{5}{\milli\gram} \\ B & \SI{5}{\gram} \\ \end{tabular}")
            .await;
    assert_eq!(rows(&events), [["A", "5 mg"], ["B", "5 g"]]);
}

#[tokio::test]
async fn issue_6187_siunitx_with_document_macros() {
    let cases = [
        (
            r"\newcommand{\speed}[1]{\SI{#1}{\metre\per\second}}",
            r"At \speed{3}.",
            "At 3 m/s.",
        ),
        (
            r"\newcommand{\kms}{\kilo\metre\per\second}",
            r"At \SI{3}{\kms}.",
            "At 3 km/s.",
        ),
        (r"\DeclareSIUnit\molar{M}", r"\SI{3}{\milli\molar}", "3 mM"),
        (
            r"\DeclareSIUnit[x=y]{\kmh}{\kilo\metre\per\hour}",
            r"\SI{3}{\kmh}",
            "3 km/h",
        ),
        (
            r"\DeclareSIUnit\cells{\text{cells}}",
            r"\SI{3}{\cells\per\metre}",
            "3 cells/m",
        ),
        ("", r"\SI{3}{\milli\molar}", "3 mmolar"),
        (r"% \DeclareSIUnit\metre{X}", r"\SI{3}{\metre}", "3 m"),
    ];
    for (preamble, latex, expected) in cases {
        assert_eq!(text_with(preamble, latex).await, expected, "{latex}");
    }
}

#[tokio::test]
async fn issue_6187_siunitx_names_used_by_other_packages_lose_no_text() {
    let cases = [
        (
            r"\newcommand{\SI}{Supporting Info}",
            r"See \SI, page 2.",
            "See Supporting Info, page 2.",
        ),
        (
            r"\newcommand{\qty}[1]{(#1)}",
            r"Two \qty{ab} apples",
            "Two (ab) apples",
        ),
        (
            r"\newcommand{\qty}[1]{(#1)}",
            r"A \qty{ab}{cd} end",
            "A (ab)cd end",
        ),
        (
            r"\newcommand{\SI}[3]{#1-#2-#3}",
            r"A \SI{a}{b}{c} end",
            "A a-b-c end",
        ),
        ("", r"See the \SI [12] here", "See the [12] here"),
        ("", r"A \unit[5]{kg} mass", "A 5 kg mass"),
    ];
    for (preamble, latex, expected) in cases {
        assert_eq!(text_with(preamble, latex).await, expected, "{latex}");
    }
}
