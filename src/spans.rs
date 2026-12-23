// SPDX-License-Identifier: Apache-2.0

//! Inline flattening that remembers where the runs went.
//!
//! Every fold in this crate flattens inline markup into one string. The
//! folds used to compute the emphasis, link and reference structure while
//! doing it and then drop it on the floor; [`Inline`] is the same flattener
//! with the offsets kept, so a `**bold**` run leaves a
//! [`pb::InlineSpan`](crate::proto::v1::InlineSpan) behind instead of
//! nothing.
//!
//! Two properties the folds depend on:
//!
//! - **Offsets are code points, not bytes.** The buffer is built one
//!   `char` at a time and counted as it is built, so a range is valid for a
//!   consumer indexing the same string as Unicode scalar values however
//!   many bytes the text takes.
//! - **A run starts where its first visible character lands.** Marks open
//!   before the text arrives, and the start offset is fixed at the moment a
//!   character is actually appended, so a mark that opens while a collapsed
//!   space is pending does not swallow the space.
//!
//! Nesting is a stack: [`Inline::open`] and [`Inline::close`] pair the way
//! the source's own start and end events do, and a run that ends up empty
//! (a `**` with nothing but whitespace in it) leaves no span at all.

use crate::proto::v1 as pb;

/// How many nested runs go on after an [`Inline::cut`]. Each cut repeats
/// every open run, so without a bound a deep nest cut many times would cost
/// its depth times the cuts. Real prose nests a handful.
const MAX_RESUMED_RUNS: usize = 16;

/// How many bytes of text the copies of one run may add up to when an
/// [`Inline::cut`] repeats it. A link with a destination of a few hundred
/// bytes goes on over hundreds of cuts; one of a hundred kilobytes is not
/// written out again.
pub const MAX_RESUMED_BYTES: usize = 64 * 1024;

/// What one open run carries, before its offsets are known.
#[derive(Debug, Clone)]
pub struct Mark {
    /// Rendering signals of the run.
    pub styles: Vec<pb::SpanStyle>,
    /// Link target, as the source wrote it.
    pub hyperlink: Option<String>,
    /// The link's title or tooltip text.
    pub link_title: Option<String>,
    /// The anchor this run defines.
    pub anchor_id: Option<String>,
    /// The key this run points at.
    pub reference: Option<String>,
    /// What `reference` points at.
    pub reference_kind: pb::ReferenceKind,
    /// Source notation flattening lost.
    pub raw: Option<String>,
    /// The run's own font family, as the source names it.
    pub font_family: Option<String>,
    /// The run's own font size, in points.
    pub font_size_pt: Option<f64>,
    /// The run's own text color, as `#rrggbb`.
    pub color: Option<String>,
    /// The run's own BCP 47 language tag, when it differs from the block's.
    pub language: Option<String>,
    /// The named character style the source puts on the run, as written.
    pub style_name: Option<String>,
    /// The interlinear annotation printed over the run.
    pub annotation: Option<String>,
}

impl Default for Mark {
    fn default() -> Self {
        Self {
            styles: Vec::new(),
            hyperlink: None,
            link_title: None,
            anchor_id: None,
            reference: None,
            reference_kind: pb::ReferenceKind::Unspecified,
            raw: None,
            font_family: None,
            font_size_pt: None,
            color: None,
            language: None,
            style_name: None,
            annotation: None,
        }
    }
}

impl Mark {
    /// A run carrying one rendering signal and nothing else.
    #[must_use]
    pub fn style(style: pb::SpanStyle) -> Self {
        Self {
            styles: vec![style],
            ..Self::default()
        }
    }

    /// A linked run.
    #[must_use]
    pub fn link(url: &str, title: Option<&str>) -> Self {
        Self {
            hyperlink: Some(url.to_owned()),
            link_title: title.filter(|t| !t.is_empty()).map(str::to_owned),
            ..Self::default()
        }
    }

    /// A run pointing at a key elsewhere in the document.
    #[must_use]
    pub fn reference(key: &str, kind: pb::ReferenceKind) -> Self {
        Self {
            reference: Some(key.to_owned()),
            reference_kind: kind,
            ..Self::default()
        }
    }

    /// The same run with one more rendering signal.
    #[must_use]
    pub fn with_style(mut self, style: pb::SpanStyle) -> Self {
        self.styles.push(style);
        self
    }

    /// The same run with the source notation flattening would have lost.
    #[must_use]
    pub fn with_raw(mut self, raw: &str) -> Self {
        self.raw = Some(raw.to_owned());
        self
    }

    /// True when the run says nothing at all, so opening it is pointless.
    fn is_silent(&self) -> bool {
        self.styles.is_empty()
            && self.hyperlink.is_none()
            && self.anchor_id.is_none()
            && self.reference.is_none()
            && self.raw.is_none()
            && self.font_family.is_none()
            && self.font_size_pt.is_none()
            && self.color.is_none()
            && self.language.is_none()
            && self.style_name.is_none()
            && self.annotation.is_none()
    }

    /// The bytes of text a copy of the mark holds.
    fn text_len(&self) -> usize {
        [
            &self.hyperlink,
            &self.link_title,
            &self.anchor_id,
            &self.reference,
            &self.raw,
            &self.font_family,
            &self.color,
            &self.language,
            &self.style_name,
            &self.annotation,
        ]
        .into_iter()
        .flatten()
        .map(String::len)
        .sum()
    }
}

/// What no space follows. Quotation marks that open in one language and close
/// in another are in neither list.
const OPENING: &str = "([{„¿¡（［｛「『【〈《";

/// What no space comes before.
const CLOSING: &str = ",.;:!?)]}%…’，．；：！？、。）］｝」』】〉》";

/// One inline text being flattened, with the runs recorded.
#[derive(Debug, Default)]
pub struct Inline {
    /// The flattened text.
    buf: String,
    /// Code points in `buf`.
    chars: u32,
    /// A collapsed whitespace run waiting for the next visible character.
    pending_space: bool,
    /// A picture stood here, waiting for the text that follows it.
    parted: bool,
    /// Open marks, innermost last, each with the offset it started at once
    /// a character has landed inside it.
    open: Vec<(Mark, Option<u32>)>,
    /// The bytes the copies of each open mark hold so far, by its place in
    /// `open`; marks no cut has met have no entry.
    resumed: Vec<usize>,
    /// Closed runs, in close order; [`Inline::take`] puts them in start
    /// order.
    spans: Vec<pb::InlineSpan>,
    /// Destination of the first link seen.
    url: Option<String>,
    /// Links seen.
    links: usize,
    /// Depth of open links, so text inside one is not "outside".
    open_links: usize,
    /// Non-whitespace text seen outside any link.
    outside: bool,
    /// Non-whitespace text seen at all. A buffer of line breaks and spaces
    /// alone (`<p><br/><br/></p>`, a spacer cell) is no text.
    visible: bool,
}

impl Inline {
    /// Append inline text, collapsing runs of whitespace to one space.
    pub fn push(&mut self, text: &str) {
        if self.parted
            && let Some(next) = text.chars().next()
        {
            self.parted = false;
            self.pending_space |= !CLOSING.contains(next);
        }
        if self.open_links == 0 && !text.trim().is_empty() {
            self.outside = true;
        }
        for c in text.chars() {
            if c.is_whitespace() {
                self.pending_space = !self.buf.is_empty();
            } else {
                if self.pending_space {
                    self.buf.push(' ');
                    self.chars += 1;
                    self.pending_space = false;
                }
                self.visible = true;
                self.start_open();
                self.buf.push(c);
                self.chars += 1;
            }
        }
    }

    /// Append inline text exactly as written, whitespace included.
    ///
    /// For the formats whose text unit is not prose: a WebVTT cue keeps the
    /// spacing and the line breaks the author timed the audio against, so
    /// collapsing them would change what the consumer is handed. The offset
    /// bookkeeping is the same, which is the point of it being here rather
    /// than a second flattener in the fold.
    pub fn push_verbatim(&mut self, text: &str) {
        self.parted &= text.is_empty();
        if self.open_links == 0 && !text.trim().is_empty() {
            self.outside = true;
        }
        if !text.trim().is_empty() {
            self.visible = true;
        }
        if self.pending_space && !text.is_empty() {
            self.buf.push(' ');
            self.chars += 1;
            self.pending_space = false;
        }
        for c in text.chars() {
            self.start_open();
            self.buf.push(c);
            self.chars += 1;
        }
    }

    /// Record a word break: a soft or hard line break, an element boundary.
    pub fn space(&mut self) {
        self.pending_space = !self.buf.is_empty();
    }

    /// Record that a picture stands here. It parts the text on its two sides,
    /// but leaves no space behind what opens or before what closes.
    pub fn part(&mut self) {
        self.parted = self.buf.ends_with(|last: char| !OPENING.contains(last));
    }

    /// True when nothing visible has been pushed yet: whitespace and line
    /// breaks alone do not count.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.visible
    }

    /// The code points appended so far, which is where the next character
    /// lands.
    #[must_use]
    pub const fn len(&self) -> u32 {
        self.chars
    }

    /// Open a run. Every open run is closed by [`Inline::close`], innermost
    /// first, exactly as the source's own start and end events pair.
    pub fn open(&mut self, mark: Mark) {
        // A mark that says nothing yet is still stacked with its real
        // start, because a run can learn what it says after its text has
        // landed: a ruby element states its reading only once the base text
        // is behind it. Whether the run is worth recording is decided at
        // `close`, when the mark is final.
        self.open.push((mark, None));
    }

    /// Give the innermost open run its interlinear annotation.
    ///
    /// A ruby element writes its reading after the base text it sits over,
    /// so the run cannot carry it at the moment it opens.
    pub fn annotate(&mut self, annotation: &str) {
        if let Some((mark, _)) = self.open.last_mut()
            && !annotation.is_empty()
        {
            mark.annotation = Some(annotation.to_owned());
        }
    }

    /// Close the innermost open run, recording it when it covered text.
    pub fn close(&mut self) {
        let Some((mark, start)) = self.open.pop() else {
            return;
        };
        self.resumed.truncate(self.open.len());
        if mark.is_silent() {
            return;
        }
        let Some(start) = start.filter(|start| *start < self.chars) else {
            return;
        };
        self.spans.push(Self::finished(start, self.chars, mark));
    }

    /// Record a run over text that is already in the buffer.
    ///
    /// A ruby base is written before its `<rt>` reading arrives, so the run
    /// cannot be opened and closed around the append the way a `<b>` can.
    /// A silent mark or an empty range records nothing.
    pub fn record(&mut self, start: u32, end: u32, mark: Mark) {
        if start >= end || mark.is_silent() {
            return;
        }
        self.spans.push(Self::finished(start, end, mark));
    }

    /// Open a link run and count it for the whole-block link rule.
    pub fn open_link(&mut self, url: &str, title: Option<&str>) {
        self.open_link_mark(Mark::link(url, title));
    }

    /// Open a link run described by a whole mark, so a link that also
    /// declares an anchor or points at a fragment stays one run rather
    /// than two overlapping ones.
    pub fn open_link_mark(&mut self, mark: Mark) {
        if self.links == 0 {
            self.url.clone_from(&mark.hyperlink);
        }
        self.links += 1;
        self.open_links += 1;
        self.open(mark);
    }

    /// Close the innermost link run.
    pub fn close_link(&mut self) {
        self.open_links = self.open_links.saturating_sub(1);
        self.close();
    }

    /// Push one run of text wrapped in a mark, for a source construct that
    /// arrives as a single unit (a footnote marker, a citation key).
    pub fn push_marked(&mut self, text: &str, mark: Mark) {
        self.open(mark);
        self.push(text);
        self.close();
    }

    /// Record that content the flattener cannot see sits outside any link,
    /// so the block is more than one link even though no text says so.
    pub fn mark_outside(&mut self) {
        if self.open_links == 0 {
            self.outside = true;
        }
    }

    /// The block's hyperlink when the block is, in its entirety, one link.
    ///
    /// Kept for `TextBlock.hyperlink`, which predates spans and stays the
    /// answer to "is this whole item a link"; every other link now survives
    /// as a span.
    #[must_use]
    pub fn hyperlink(&self) -> Option<String> {
        if self.links == 1 && !self.outside {
            self.url.clone()
        } else {
            None
        }
    }

    /// The flattened text and its runs, in start order, outermost first
    /// where two runs start together. The flattener is empty afterwards.
    pub fn take(&mut self) -> (String, Vec<pb::InlineSpan>) {
        self.pending_space = false;
        self.parted = false;
        self.chars = 0;
        self.open.clear();
        self.resumed.clear();
        let visible = std::mem::take(&mut self.visible);
        let mut spans = std::mem::take(&mut self.spans);
        let buf = std::mem::take(&mut self.buf);
        if !visible {
            // Only whitespace landed: no text, and no run over it.
            return (String::new(), Vec::new());
        }
        spans.sort_by_key(|span| {
            let range = span.range.unwrap_or_default();
            (range.start, u32::MAX - range.end)
        });
        (buf, spans)
    }

    /// [`take`](Self::take) in the middle of the source's runs: a run that is
    /// still open covers the text so far, and goes on over the text after it.
    /// Of more than [`MAX_RESUMED_RUNS`] open runs the inner ones end here,
    /// and so does a run whose copies reach [`MAX_RESUMED_BYTES`].
    pub fn cut(&mut self) -> (String, Vec<pb::InlineSpan>) {
        let mut open = std::mem::take(&mut self.open);
        let mut resumed = std::mem::take(&mut self.resumed);
        resumed.resize(open.len(), 0);
        for ((mark, start), copied) in open.iter_mut().zip(&mut resumed).rev() {
            if let Some(start) = start.take()
                && !mark.is_silent()
            {
                *copied += mark.text_len();
                let span = if *copied > MAX_RESUMED_BYTES {
                    std::mem::take(mark)
                } else {
                    mark.clone()
                };
                self.spans.push(Self::finished(start, self.chars, span));
                // The anchor is where the run begins.
                mark.anchor_id = None;
            }
        }
        // The source still closes every one of them, so they stay stacked.
        for (mark, _) in open.iter_mut().skip(MAX_RESUMED_RUNS) {
            *mark = Mark::default();
        }
        let taken = self.take();
        self.open = open;
        self.resumed = resumed;
        taken
    }

    /// Take the buffer and its runs verbatim, keeping whitespace-only text.
    ///
    /// WebVTT cue text preserves leading, trailing, and standalone whitespace
    /// lines as written (`docling-core` `#1031`), unlike prose blocks where
    /// whitespace alone means an empty paragraph.
    pub fn take_verbatim(&mut self) -> (String, Vec<pb::InlineSpan>) {
        self.pending_space = false;
        self.parted = false;
        self.chars = 0;
        self.open.clear();
        self.resumed.clear();
        let _ = std::mem::take(&mut self.visible);
        let mut spans = std::mem::take(&mut self.spans);
        let buf = std::mem::take(&mut self.buf);
        if buf.is_empty() {
            return (String::new(), Vec::new());
        }
        spans.sort_by_key(|span| {
            let range = span.range.unwrap_or_default();
            (range.start, u32::MAX - range.end)
        });
        (buf, spans)
    }

    /// One finished run. The caller has already decided the range is real
    /// and the mark says something.
    fn finished(start: u32, end: u32, mark: Mark) -> pb::InlineSpan {
        pb::InlineSpan {
            range: Some(pb::IntRange { start, end }),
            styles: mark.styles.iter().map(|style| *style as i32).collect(),
            hyperlink: mark.hyperlink,
            link_title: mark.link_title,
            anchor_id: mark.anchor_id,
            reference: mark.reference,
            reference_kind: mark.reference_kind as i32,
            raw: mark.raw,
            font_family: mark.font_family,
            font_size_pt: mark.font_size_pt,
            color: mark.color,
            language: mark.language,
            style_name: mark.style_name,
            annotation: mark.annotation,
            // A field code is something a word processor declares; no markup
            // format in this build does.
            field_code: None,
        }
    }

    /// Fix the start offset of every open run that has not seen a character
    /// yet: the run begins where the character about to be pushed lands.
    fn start_open(&mut self) {
        for (_, start) in &mut self.open {
            if start.is_none() {
                *start = Some(self.chars);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(span: &pb::InlineSpan) -> (u32, u32) {
        let range = span.range.unwrap_or_default();
        (range.start, range.end)
    }

    #[test]
    fn a_run_covers_exactly_its_own_text() {
        let mut inline = Inline::default();
        inline.push("see ");
        inline.open(Mark::style(pb::SpanStyle::Bold));
        inline.push("this");
        inline.close();
        inline.push(" now");
        let (text, spans) = inline.take();
        assert_eq!(text, "see this now");
        assert_eq!(spans.len(), 1);
        assert_eq!(range(&spans[0]), (4, 8));
        assert_eq!(&text[4..8], "this");
    }

    #[test]
    fn offsets_count_code_points_not_bytes() {
        let mut inline = Inline::default();
        inline.push("héllo wörld ");
        inline.open(Mark::style(pb::SpanStyle::Italic));
        inline.push("λόγος");
        inline.close();
        let (text, spans) = inline.take();
        assert_eq!(text, "héllo wörld λόγος");
        // Twelve code points precede the run; the bytes are far more.
        assert_eq!(range(&spans[0]), (12, 17));
        assert!(text.len() > 17, "the byte length is not the code point one");
        let run: String = text.chars().skip(12).take(5).collect();
        assert_eq!(run, "λόγος");
    }

    #[test]
    fn a_pending_space_stays_outside_the_run_that_follows_it() {
        let mut inline = Inline::default();
        inline.push("a\n");
        inline.open(Mark::style(pb::SpanStyle::Bold));
        inline.push("  b");
        inline.close();
        let (text, spans) = inline.take();
        assert_eq!(text, "a b");
        assert_eq!(range(&spans[0]), (2, 3), "the collapsed space is not bold");
    }

    #[test]
    fn a_run_open_across_a_cut_covers_both_sides_and_anchors_once() {
        let mut inline = Inline::default();
        inline.push("a ");
        inline.open(Mark {
            anchor_id: Some("x".to_owned()),
            ..Mark::style(pb::SpanStyle::Bold)
        });
        inline.push("b ");
        let (text, spans) = inline.cut();
        assert_eq!((text.as_str(), range(&spans[0])), ("a b", (2, 3)));
        assert_eq!(spans[0].anchor_id.as_deref(), Some("x"));
        inline.push(" c");
        inline.close();
        inline.push(" d");
        let (text, spans) = inline.take();
        assert_eq!((text.as_str(), range(&spans[0])), ("c d", (0, 1)));
        assert_eq!(spans[0].anchor_id, None);
    }

    #[test]
    fn a_cut_resumes_a_bounded_number_of_open_runs() {
        let mut inline = Inline::default();
        for _ in 0..MAX_RESUMED_RUNS + 5 {
            inline.open(Mark::style(pb::SpanStyle::Bold));
        }
        inline.push("a");
        assert_eq!(inline.cut().1.len(), MAX_RESUMED_RUNS + 5);
        inline.push("b");
        for _ in 0..MAX_RESUMED_RUNS + 5 {
            inline.close();
        }
        assert_eq!(inline.take().1.len(), MAX_RESUMED_RUNS);
    }

    #[test]
    fn nested_runs_both_survive_and_come_back_in_start_order() {
        let mut inline = Inline::default();
        inline.open(Mark::style(pb::SpanStyle::Bold));
        inline.push("bold ");
        inline.open(Mark::style(pb::SpanStyle::Italic));
        inline.push("both");
        inline.close();
        inline.close();
        let (_, spans) = inline.take();
        assert_eq!(range(&spans[0]), (0, 9), "the outer run comes first");
        assert_eq!(spans[0].styles, vec![pb::SpanStyle::Bold as i32]);
        assert_eq!(range(&spans[1]), (5, 9));
        assert_eq!(spans[1].styles, vec![pb::SpanStyle::Italic as i32]);
    }

    #[test]
    fn an_empty_run_leaves_no_span() {
        let mut inline = Inline::default();
        inline.open(Mark::style(pb::SpanStyle::Bold));
        inline.push("   ");
        inline.close();
        inline.push("x");
        let (text, spans) = inline.take();
        assert_eq!(text, "x");
        assert!(spans.is_empty());
    }

    #[test]
    fn every_link_becomes_a_span_and_the_whole_block_rule_still_holds() {
        let mut whole = Inline::default();
        whole.open_link("https://example.com", Some("Home"));
        whole.push("Docs");
        whole.close_link();
        assert_eq!(whole.hyperlink().as_deref(), Some("https://example.com"));
        let (_, spans) = whole.take();
        assert_eq!(spans[0].hyperlink.as_deref(), Some("https://example.com"));
        assert_eq!(spans[0].link_title.as_deref(), Some("Home"));

        let mut prose = Inline::default();
        prose.push("see ");
        prose.open_link("https://a.example", None);
        prose.push("one");
        prose.close_link();
        prose.push(" and ");
        prose.open_link("https://b.example", None);
        prose.push("two");
        prose.close_link();
        assert!(prose.hyperlink().is_none(), "two links is not one link");
        let (text, spans) = prose.take();
        assert_eq!(text, "see one and two");
        assert_eq!(spans.len(), 2, "both URLs survive as spans");
        assert_eq!(range(&spans[0]), (4, 7));
        assert_eq!(range(&spans[1]), (12, 15));
    }

    #[test]
    fn a_reference_run_carries_its_key_and_kind() {
        let mut inline = Inline::default();
        inline.push("as shown in ");
        inline.push_marked(
            "knuth84",
            Mark::reference("knuth84", pb::ReferenceKind::Citation),
        );
        let (text, spans) = inline.take();
        assert_eq!(text, "as shown in knuth84");
        assert_eq!(spans[0].reference.as_deref(), Some("knuth84"));
        assert_eq!(
            spans[0].reference_kind,
            pb::ReferenceKind::Citation as i32,
            "the kind survives, not a bracketed string"
        );
    }
}
