//! Paragraph layout: font fallback per grapheme, shaping, line breaking
//! (UAX #14), alignment and cursor geometry.
//!
//! Positions are indices of characters (`char`s) of the concatenated text of
//! all spans; the cursor only stops at grapheme boundaries.

use unicode_linebreak::{BreakOpportunity, linebreaks};
use unicode_segmentation::UnicodeSegmentation;

use crate::{FaceId, FamilyId, FontStyle, FontSystem};

/// Look of a span of text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpanStyle {
    pub font: FontStyle,
    /// Size in pixels.
    pub size: f32,
    /// Premultiplied-free RGBA.
    pub color: [u8; 4],
    pub background: Option<[u8; 4]>,
    pub underline: bool,
    pub strike: bool,
}

/// Text with one style.
#[derive(Clone, Debug)]
pub struct Span<'a> {
    pub text: &'a str,
    pub style: SpanStyle,
}

/// How the lines of a paragraph are aligned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    /// On the left.
    #[default]
    Left,
    /// Lines wrapped for the width stretch their spaces to fill it (not
    /// those of monospace text); the last line of a paragraph (ended by a
    /// newline or by the text) and a line that is alone stay on the left.
    Justify,
}

/// How a paragraph is laid out, beyond its spans and its width (see
/// [`TextLayout::with_options`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutOptions {
    /// How its lines are aligned.
    pub align: Align,
    /// Columns between tab stops, in spaces.
    pub tab_width: usize,
    /// Room left empty above each line, in pixels, for what is drawn over
    /// its text (notes over its words): the lines are that much further
    /// apart, their tops, carets and selections those of their text, below
    /// it. A point in it hits the line under it.
    pub above: f32,
}

impl Default for LayoutOptions {
    fn default() -> LayoutOptions {
        LayoutOptions { align: Align::Left, tab_width: TAB_WIDTH, above: 0.0 }
    }
}

/// A glyph placed in the layout.
#[derive(Clone, Copy, Debug)]
pub struct PlacedGlyph {
    pub face: FaceId,
    pub id: u32,
    pub size: f32,
    /// Pen position (x fractional, y on the baseline, whole pixels).
    pub x: f32,
    pub y: f32,
    pub color: [u8; 4],
}

/// One visual line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    /// First character.
    pub start: usize,
    /// One past the last character, including a trailing newline or the
    /// space the line was broken at.
    pub end: usize,
    /// Last cursor position shown on this line.
    pub last: usize,
    pub top: f32,
    pub height: f32,
    pub baseline: f32,
    /// Unwrapped pen position of `start`.
    x0: f32,
    /// Room added after each space between `stretch_from` and
    /// `stretch_to` (its first visible character and its visible end),
    /// when the line is justified.
    stretch: f32,
    stretch_from: usize,
    stretch_to: usize,
}

/// A filled rectangle behind text: `[x0, y0, x1, y1]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Background {
    pub rect: [f32; 4],
    pub color: [u8; 4],
}

/// A laid out paragraph.
#[derive(Clone, Debug)]
pub struct TextLayout {
    pub glyphs: Vec<PlacedGlyph>,
    pub lines: Vec<Line>,
    pub backgrounds: Vec<Background>,
    /// Underlines and strikethrough lines, drawn over the text.
    pub decorations: Vec<Background>,
    pub width: f32,
    pub height: f32,
    /// Unwrapped pen position before each character, plus the end.
    xs: Vec<f32>,
    /// Whether a cursor may stop before each character (and at the end).
    boundary: Vec<bool>,
    /// Spaces that stretch when a line is justified before each character
    /// (and the end).
    spaces: Vec<u32>,
}

/// Whether a character stretches in a justified line: a space between
/// words (not a no-break space, which keeps what it joins together), unless
/// it is monospace, which keeps its columns.
fn stretches(c: char, style: &SpanStyle) -> bool {
    c == ' ' && style.font.family != FamilyId::MONO
}

impl Line {
    /// Position of character `i` on the line (`i` in `start..=end`), from
    /// its unwrapped position.
    fn x(&self, xs: &[f32], spaces: &[u32], i: usize) -> f32 {
        let mut x = xs[i] - self.x0;
        if self.stretch > 0.0 {
            let n = |j: usize| spaces[j.clamp(self.stretch_from, self.stretch_to)];
            x += self.stretch * (n(i) - n(self.stretch_from)) as f32;
        }
        x
    }
}

/// Columns between tab stops, in spaces, unless the layout says otherwise
/// (see [`TextLayout::with_tab_width`]).
pub const TAB_WIDTH: usize = 4;

/// A run of characters shaped together.
struct Item {
    start: usize,
    end: usize,
    span: usize,
    face: FaceId,
}

impl TextLayout {
    /// Lays out `spans`, wrapping lines at `max_width` pixels, on the left.
    /// An empty text still has one line, as tall as the first span's font.
    pub fn new(fs: &mut FontSystem, spans: &[Span], max_width: f32) -> TextLayout {
        TextLayout::aligned(fs, spans, max_width, Align::Left)
    }

    /// Lays out `spans`, wrapping lines at `max_width` pixels, aligned as `align` says.
    pub fn aligned(fs: &mut FontSystem, spans: &[Span], max_width: f32, align: Align) -> TextLayout {
        TextLayout::with_tab_width(fs, spans, max_width, align, TAB_WIDTH)
    }

    /// Lays out `spans`, wrapping lines at `max_width` pixels, aligned as
    /// `align` says, its tab stops `tab_width` spaces apart.
    pub fn with_tab_width(fs: &mut FontSystem, spans: &[Span], max_width: f32, align: Align, tab_width: usize) -> TextLayout {
        TextLayout::with_options(fs, spans, max_width, LayoutOptions { align, tab_width, above: 0.0 })
    }

    /// Lays out `spans`, wrapping lines at `max_width` pixels, as `options`
    /// say.
    pub fn with_options(fs: &mut FontSystem, spans: &[Span], max_width: f32, options: LayoutOptions) -> TextLayout {
        let LayoutOptions { align, tab_width, above } = options;
        let above = above.max(0.0).round();
        let default_style = spans.first().map(|s| s.style).unwrap_or(SpanStyle {
            font: FontStyle::default(),
            size: 16.0,
            color: [255; 4],
            background: None,
            underline: false,
            strike: false,
        });
        let text: String = spans.iter().map(|s| s.text).collect();
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len();
        let mut span_of = Vec::with_capacity(n);
        let mut span_start = Vec::with_capacity(spans.len() + 1);
        let mut boundary = vec![false; n + 1];
        boundary[n] = true;
        let mut items: Vec<Item> = vec![];

        // Fonts per grapheme, grouped into items.
        let mut pos = 0;
        for (si, span) in spans.iter().enumerate() {
            span_start.push(pos);
            for g in span.text.graphemes(true) {
                let len = g.chars().count();
                boundary[pos] = true;
                span_of.extend(std::iter::repeat_n(si, len));
                let control = g.chars().all(char::is_control);
                if !control {
                    let face = fs.face_for(span.style.font, g);
                    match items.last_mut() {
                        Some(it) if it.end == pos && it.span == si && it.face == face => it.end += len,
                        _ => items.push(Item { start: pos, end: pos + len, span: si, face }),
                    }
                }
                pos += len;
            }
        }
        span_start.push(n);

        // Shaping: pen positions per character and glyphs in unwrapped coordinates.
        let mut xs = vec![0.0f32; n + 1];
        let mut glyphs: Vec<(usize, PlacedGlyph)> = vec![];
        let mut pen = 0.0f32;
        let mut next_char = 0;
        // Pen position where the current hard line starts (tab stops count from it).
        let mut line_x = 0.0f32;
        // Characters between items are controls: tabs go to the next tab
        // stop, newlines start a hard line, the others take no room.
        let mut controls = |fs: &mut FontSystem, from: usize, to: usize, pen: &mut f32, xs: &mut [f32]| {
            for i in from..to {
                xs[i] = *pen;
                match chars[i] {
                    '\t' => {
                        let style = spans[span_of[i]].style;
                        let face = fs.primary(style.font);
                        let space = fs.shape(face, style.size, &[(' ', 0)]).first().map_or(style.size / 2.0, |g| g.advance);
                        let stop = space * tab_width.max(1) as f32;
                        if stop > 0.0 {
                            *pen = line_x + ((*pen - line_x) / stop + 1e-3).floor() * stop + stop;
                        }
                    }
                    '\n' => line_x = *pen,
                    _ => {}
                }
            }
        };
        for it in &items {
            controls(fs, next_char, it.start, &mut pen, &mut xs);
            xs[it.start] = pen;
            let style = spans[it.span].style;
            let input: Vec<(char, usize)> = (it.start..it.end).map(|i| (chars[i], i)).collect();
            let shaped = fs.shape(it.face, style.size, &input);
            let mut k = 0;
            while k < shaped.len() {
                let cluster = shaped[k].cluster;
                let mut advance = 0.0;
                let mut j = k;
                while j < shaped.len() && shaped[j].cluster == cluster {
                    let g = shaped[j];
                    glyphs.push((
                        cluster,
                        PlacedGlyph {
                            face: it.face,
                            id: g.id,
                            size: style.size,
                            x: pen + advance + g.x_offset,
                            y: -g.y_offset,
                            color: style.color,
                        },
                    ));
                    advance += g.advance;
                    j += 1;
                }
                let cluster_end = shaped.get(j).map_or(it.end, |g| g.cluster).max(cluster + 1).min(it.end);
                // A cluster with several graphemes (a ligature) shares its advance.
                let stops = (cluster..cluster_end).filter(|&i| boundary[i]).count().max(1) as f32;
                let mut seen = 0.0;
                for i in cluster..cluster_end {
                    if boundary[i] && i > cluster {
                        seen += 1.0;
                    }
                    xs[i] = pen + advance * seen / stops;
                }
                pen += advance;
                k = j;
            }
            next_char = it.end;
        }
        controls(fs, next_char, n, &mut pen, &mut xs);
        xs[n] = pen;

        // Line breaking.
        let byte_to_char = {
            let mut m = vec![0; text.len() + 1];
            for (ci, (bi, _)) in text.char_indices().enumerate() {
                m[bi] = ci;
            }
            m[text.len()] = n;
            m
        };
        let visible_end = |start: usize, end: usize| {
            let mut e = end;
            while e > start && chars[e - 1].is_whitespace() {
                e -= 1;
            }
            e
        };
        let width_of = |start: usize, end: usize| xs[visible_end(start, end)] - xs[start];
        let mut spaces = Vec::with_capacity(n + 1);
        let mut count = 0;
        for (&c, &si) in chars.iter().zip(&span_of) {
            spaces.push(count);
            count += u32::from(stretches(c, &spans[si].style));
        }
        spaces.push(count);
        // (start, end, hard)
        let mut ranges: Vec<(usize, usize, bool)> = vec![];
        let mut start = 0;
        let mut last_ok: Option<usize> = None;
        for (b, kind) in linebreaks(&text) {
            let b = byte_to_char[b];
            if width_of(start, b) > max_width
                && let Some(ok) = last_ok
                && ok > start
            {
                ranges.push((start, ok, false));
                start = ok;
            }
            // A word wider than the line is broken between graphemes.
            while width_of(start, b) > max_width {
                let mut e = start + 1;
                while e < b && !boundary[e] {
                    e += 1;
                }
                let mut cut = e;
                while e < b {
                    e += 1;
                    while e < b && !boundary[e] {
                        e += 1;
                    }
                    if xs[e] - xs[start] > max_width {
                        break;
                    }
                    cut = e;
                }
                if cut >= b {
                    break;
                }
                ranges.push((start, cut, false));
                start = cut;
            }
            if kind == BreakOpportunity::Mandatory {
                ranges.push((start, b, true));
                start = b;
                last_ok = None;
            } else {
                last_ok = Some(b);
            }
        }
        if ranges.last().is_none_or(|r| r.1 < n || (n > 0 && chars[n - 1] == '\n')) {
            ranges.push((start, n, true));
        }

        // Vertical metrics and placement.
        let mut lines = vec![];
        let mut placed = vec![];
        let mut backgrounds = vec![];
        let mut decorations = vec![];
        let mut top = 0.0f32;
        let mut width = 0.0f32;
        let mut gi = 0;
        for &(s, e, hard) in &ranges {
            top += above;
            let first = gi;
            while gi < glyphs.len() && glyphs[gi].0 < e {
                gi += 1;
            }
            let base_style = span_of.get(s).or(span_of.last()).map_or(default_style, |&i| spans[i].style);
            // A line is as tall as the fonts of its spans: glyphs from
            // fallback fonts (symbols, emoji) do not make it taller.
            let mut faces: Vec<(FaceId, f32)> = vec![(fs.primary(base_style.font), base_style.size)];
            for &(i, ref g) in &glyphs[first..gi] {
                let style = span_of.get(i).map_or(default_style, |&k| spans[k].style);
                faces.push((fs.primary(style.font), g.size));
            }
            faces.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
            faces.dedup();
            let (mut ascent, mut descent, mut gap) = (0.0f32, 0.0f32, 0.0f32);
            for (f, size) in faces {
                let m = fs.metrics(f, size);
                ascent = ascent.max(m.ascent);
                descent = descent.max(m.descent);
                gap = gap.max(m.line_gap);
            }
            let ascent = ascent.ceil();
            let height = ascent + descent.ceil() + gap.round();
            let baseline = top + ascent;
            let x0 = xs[s];
            let ve = visible_end(s, e);
            // A justified line wrapped for the width fills it: its spaces
            // between words stretch (not those it starts with, which indent
            // it, nor those it ends with).
            let stretch_from = (s..ve).find(|&i| !chars[i].is_whitespace()).unwrap_or(ve);
            let stretchy = spaces[ve] - spaces[stretch_from];
            let stretch = match align {
                Align::Justify if !hard && stretchy > 0 => ((max_width - (xs[ve] - x0)) / stretchy as f32).max(0.0),
                _ => 0.0,
            };
            let last = if e == n && (n == 0 || chars[n - 1] != '\n' || s == n) {
                n
            } else if hard {
                e - 1
            } else {
                (s..e).rev().find(|&i| boundary[i]).unwrap_or(s)
            };
            let line = Line { start: s, end: e, last: last.max(s), top, height, baseline, x0, stretch, stretch_from, stretch_to: ve };
            let x = |i: usize| line.x(&xs, &spaces, i);
            for &(i, g) in &glyphs[first..gi] {
                placed.push(PlacedGlyph { x: g.x - xs[i] + x(i), y: baseline + g.y, ..g });
            }
            width = width.max(x(ve));
            for (si, span) in spans.iter().enumerate() {
                let Some(color) = span.style.background else { continue };
                let (a, b) = (span_start[si].max(s), span_start[si + 1].min(if hard { e.min(last) } else { e }));
                if a < b {
                    backgrounds.push(Background { rect: [x(a), top, x(b), top + height], color });
                }
            }
            for (si, span) in spans.iter().enumerate() {
                let st = span.style;
                if !st.underline && !st.strike {
                    continue;
                }
                // Trailing spaces of the line are not decorated.
                let (a, b) = (span_start[si].max(s), span_start[si + 1].min(ve));
                if a >= b {
                    continue;
                }
                let face = fs.primary(st.font);
                let m = fs.metrics(face, st.size);
                let thickness = m.line_thickness.round().max(1.0);
                let mut line_at = |center: f32| {
                    let y = (center - thickness / 2.0).round();
                    decorations.push(Background { rect: [x(a), y, x(b), y + thickness], color: st.color });
                };
                if st.underline {
                    line_at(baseline + m.underline_offset);
                }
                if st.strike {
                    line_at(baseline - m.strike_offset);
                }
            }
            lines.push(line);
            top += height;
        }

        TextLayout { glyphs: placed, lines, backgrounds, decorations, width, height: top, xs, boundary, spaces }
    }

    /// Number of cursor positions' characters (the text's length in chars).
    pub fn len(&self) -> usize {
        self.xs.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Position of character `i` on line `l`.
    fn x(&self, l: &Line, i: usize) -> f32 {
        l.x(&self.xs, &self.spaces, i)
    }

    /// Index of the line showing cursor position `i`.
    pub fn line_of(&self, i: usize) -> usize {
        let i = i.min(self.len());
        self.lines.iter().rposition(|l| l.start <= i).unwrap_or(0)
    }

    /// Caret at position `i`: `(x, top, height)`.
    pub fn caret(&self, i: usize) -> (f32, f32, f32) {
        let i = i.min(self.len());
        let l = &self.lines[self.line_of(i)];
        (self.x(l, i), l.top, l.height)
    }

    /// Nearest cursor position to `x` on line `line`.
    pub fn hit_line(&self, line: usize, x: f32) -> usize {
        let l = &self.lines[line.min(self.lines.len() - 1)];
        (l.start..=l.last)
            .filter(|&i| self.boundary[i])
            .min_by(|&a, &b| (self.x(l, a) - x).abs().total_cmp(&(self.x(l, b) - x).abs()))
            .unwrap_or(l.start)
    }

    /// Nearest cursor position to a point.
    pub fn hit(&self, x: f32, y: f32) -> usize {
        let line = self.lines.iter().position(|l| y < l.top + l.height).unwrap_or(self.lines.len() - 1);
        self.hit_line(line, x)
    }

    /// First and last cursor positions of the line showing `i`.
    pub fn row_bounds(&self, i: usize) -> (usize, usize) {
        let l = &self.lines[self.line_of(i)];
        (l.start, l.last)
    }

    /// Rectangles `[x0, y0, x1, y1]` covering characters `a..b`, one per
    /// line. A range going past the end of a line shows a little of the
    /// line break.
    pub fn range_rects(&self, a: usize, b: usize) -> Vec<[f32; 4]> {
        let mut out = vec![];
        for l in &self.lines {
            let (lo, hi) = (a.max(l.start), b.min(l.last));
            if lo > hi {
                continue;
            }
            let x0 = self.x(l, lo);
            let mut x1 = self.x(l, hi);
            if b > l.last {
                x1 += (l.height * 0.3).round();
            }
            if x1 > x0 {
                out.push([x0, l.top, x1, l.top + l.height]);
            }
        }
        out
    }

    /// Position `delta` lines above (negative) or below `i`, at the same x.
    /// `None` past the first or last line.
    pub fn vertical(&self, i: usize, delta: i32) -> Option<usize> {
        let target = self.line_of(i) as i64 + delta as i64;
        if target < 0 || target >= self.lines.len() as i64 {
            return None;
        }
        Some(self.hit_line(target as usize, self.caret(i).0))
    }
}
