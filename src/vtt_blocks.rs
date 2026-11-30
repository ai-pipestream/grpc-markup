// SPDX-License-Identifier: Apache-2.0

//! File-level WebVTT block structure: header parsing, `NOTE` / `STYLE` /
//! `REGION` skipping, and cue-block splitting (`docling-core` `#1031`).

use std::collections::HashMap;

use crate::parse::scalar;
use crate::proto::v1 as pb;

/// The parsed file header and the raw cue blocks of a normalized WebVTT body.
pub(crate) struct VttBlocks {
    /// Text after `WEBVTT` on the signature line, when present.
    pub title: Option<String>,
    /// `Key: value` pairs from the metadata header lines.
    pub metadata: HashMap<String, pb::MetaValue>,
    /// Normalized lines of the body after header and keyword-block removal,
    /// grouped into candidate cue blocks.
    pub blocks: Vec<Vec<String>>,
}

/// Normalize WebVTT line terminators (`CRLF` and `CR` to `LF`), extract the
/// header block, strip `NOTE` / `STYLE` / `REGION` blocks, and split the
/// remaining lines into candidate cue blocks.
///
/// Only `CRLF`, `CR`, and `LF` are WebVTT line terminators; Unicode line
/// boundaries such as U+2028, U+000C, and U+0085 stay inside their line.
pub(crate) fn split_file(text: &str) -> VttBlocks {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut raw_lines: Vec<&str> = normalized.split('\n').collect();
    // Trailing line terminators at EOF are terminators of the last line, not
    // empty trailing lines inside the last cue.
    while raw_lines.len() > 1 && raw_lines.last().is_some_and(|line| line.is_empty()) {
        raw_lines.pop();
    }

    let title = raw_lines[0]
        .strip_prefix("WEBVTT")
        .map(str::trim)
        .filter(|rest| !rest.is_empty())
        .map(|rest| rest.strip_prefix("- ").unwrap_or(rest).to_owned());

    // Header lines follow `WEBVTT` up to the first empty line or the first
    // line containing cue timings (`-->`). Whitespace-only lines without `-->`
    // inside the header belong to the header and are skipped with it.
    let mut metadata = HashMap::new();
    let mut at = 1;
    while at < raw_lines.len() && !raw_lines[at].is_empty() && !raw_lines[at].contains("-->") {
        if let Some((key, value)) = raw_lines[at].split_once(':') {
            let key = key.trim();
            let value = value.trim();
            if !key.is_empty() && !value.is_empty() && !key.contains(' ') {
                metadata.insert(key.to_ascii_lowercase(), scalar(value));
            }
        }
        at += 1;
    }
    while at < raw_lines.len() && raw_lines[at].is_empty() {
        at += 1;
    }

    let filtered = strip_keyword_blocks(&raw_lines[at..]);
    let blocks = split_cue_blocks(&filtered);
    VttBlocks {
        title,
        metadata,
        blocks,
    }
}

/// Remove `NOTE`, `STYLE`, and `REGION` blocks.
///
/// A keyword block starts only at the beginning of the body or immediately
/// after an empty line, so cue text lines such as `NOTE: buy milk` stay in
/// their cue. A keyword block ends only at an empty line or where a line with
/// cue timings (`-->`) starts; whitespace-only lines inside the block do not
/// end it.
fn strip_keyword_blocks<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    let mut at_block_boundary = true;
    while i < lines.len() {
        let line = lines[i];
        if line.is_empty() {
            out.push(line);
            at_block_boundary = true;
            i += 1;
            continue;
        }
        if at_block_boundary && starts_keyword_block(line) {
            i += 1;
            while i < lines.len() && !lines[i].is_empty() && !lines[i].contains("-->") {
                i += 1;
            }
            if i < lines.len() && lines[i].is_empty() {
                i += 1;
            }
            at_block_boundary = true;
            continue;
        }
        out.push(line);
        at_block_boundary = false;
        i += 1;
    }
    while out.first().is_some_and(|line| line.is_empty()) {
        out.remove(0);
    }
    while out.last().is_some_and(|line| line.is_empty()) {
        out.pop();
    }
    out
}

/// True when `line` starts with `NOTE`, `STYLE`, or `REGION` at an ASCII word
/// boundary (`(STYLE|NOTE|REGION)\b`).
fn starts_keyword_block(line: &str) -> bool {
    for keyword in ["NOTE", "STYLE", "REGION"] {
        if let Some(rest) = line.strip_prefix(keyword)
            && !rest
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return true;
        }
    }
    false
}

/// True when a cue starts at `lines[index]`: either `lines[index]` carries
/// `-->`, or `lines[index]` is a non-empty identifier line followed by a line
/// carrying `-->`.
fn starts_cue(lines: &[&str], index: usize) -> bool {
    if index >= lines.len() {
        return false;
    }
    lines[index].contains("-->")
        || (!lines[index].is_empty() && index + 1 < lines.len() && lines[index + 1].contains("-->"))
}

/// Split filtered body lines into cue blocks at empty lines.
///
/// A whitespace-only line stays in the cue block that contains it, and also
/// ends that cue block when the next cue starts right after it without an
/// empty line in between.
fn split_cue_blocks(lines: &[&str]) -> Vec<Vec<String>> {
    let mut blocks: Vec<Vec<String>> = vec![Vec::new()];
    for (index, &line) in lines.iter().enumerate() {
        if line.is_empty() {
            if !blocks.last().is_some_and(Vec::is_empty) {
                blocks.push(Vec::new());
            }
            continue;
        }
        if let Some(current) = blocks.last_mut() {
            current.push(line.to_owned());
        }
        if line.trim().is_empty() && starts_cue(lines, index + 1) {
            blocks.push(Vec::new());
        }
    }
    blocks.retain(|block| !block.is_empty());
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_blocks_are_recognized_at_word_boundaries() {
        assert!(starts_keyword_block("NOTE"));
        assert!(starts_keyword_block("NOTE a comment"));
        assert!(starts_keyword_block("NOTE: comment"));
        assert!(!starts_keyword_block("NOTEBOOK"));
        assert!(starts_keyword_block("STYLE"));
        assert!(starts_keyword_block("REGION"));
    }

    #[test]
    fn whitespace_only_line_stays_in_cue_and_splits_when_next_cue_follows() {
        let internal = split_cue_blocks(&["00:01.000 --> 00:02.000", "one", " ", "world"]);
        assert_eq!(internal.len(), 1);
        assert_eq!(
            internal[0],
            ["00:01.000 --> 00:02.000", "one", " ", "world"]
        );

        let between = split_cue_blocks(&[
            "00:01.000 --> 00:02.000",
            "one",
            " ",
            "2",
            "00:02.000 --> 00:03.000",
            "two",
        ]);
        assert_eq!(between.len(), 2);
        assert_eq!(between[0], ["00:01.000 --> 00:02.000", "one", " "]);
        assert_eq!(between[1], ["2", "00:02.000 --> 00:03.000", "two"]);
    }
}
