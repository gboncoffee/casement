//! These tests use the fonts installed on the machine (Liberation, plus any
//! fonts covering CJK, Greek and emoji).

use casement_text::{Align, FamilyId, FontStyle, FontSystem, LayoutOptions, Span, SpanStyle, TextLayout};

fn fs() -> FontSystem {
    FontSystem::new("Liberation Sans", "Liberation Mono").expect("fontconfig and Liberation fonts")
}

fn style(size: f32) -> SpanStyle {
    SpanStyle { font: FontStyle::default(), size, color: [255; 4], background: None, underline: false, strike: false }
}

fn layout(fs: &mut FontSystem, text: &str, width: f32) -> TextLayout {
    TextLayout::new(fs, &[Span { text, style: style(16.0) }], width)
}

#[test]
fn styles_match_the_requested_family() {
    let mut fs = fs();
    for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
        let f = fs.primary(FontStyle { bold, italic, ..Default::default() });
        assert_eq!(fs.family(f), "Liberation Sans");
        let name = fs.file(f).file_name().unwrap().to_string_lossy().to_lowercase();
        assert_eq!(name.contains("bold"), bold, "{name}");
        assert_eq!(name.contains("italic"), italic, "{name}");
    }
    let m = fs.primary(FontStyle { family: FamilyId::MONO, ..Default::default() });
    assert_eq!(fs.family(m), "Liberation Mono");
}

#[test]
fn fallback_finds_fonts_for_missing_characters() {
    let mut fs = fs();
    let s = FontStyle::default();
    let primary = fs.primary(s);
    assert_eq!(fs.face_for(s, "a"), primary);
    assert_eq!(fs.face_for(s, "α"), primary, "Liberation has Greek");
    let cjk = fs.face_for(s, "你");
    assert_ne!(cjk, primary);
    assert!(fs.family(cjk).contains("CJK") || fs.family(cjk).contains("Han"), "{}", fs.family(cjk));
    let emoji = fs.face_for(s, "😀");
    assert_ne!(emoji, primary);
    assert!(fs.raster(emoji, fs.shape(emoji, 16.0, &[('😀', 0)])[0].id, 16.0, 0).is_some(), "emoji has an outline");
}

#[test]
fn kerning_is_applied() {
    let mut fs = fs();
    let f = fs.primary(FontStyle::default());
    let width = |t: &[(char, usize)]| fs.shape(f, 32.0, t).iter().map(|g| g.advance).sum::<f32>();
    let pair = width(&[('A', 0), ('V', 1)]);
    let apart = width(&[('A', 0)]) + width(&[('V', 0)]);
    assert!(pair < apart, "{pair} < {apart}");
}

#[test]
fn lines_wrap_within_the_width() {
    let mut fs = fs();
    let text = "The quick brown fox jumps over the lazy dog and keeps running far away.";
    let l = layout(&mut fs, text, 150.0);
    assert!(l.lines.len() > 2);
    assert!(l.width <= 150.0);
    for w in l.lines.windows(2) {
        assert_eq!(w[0].end, w[1].start);
        assert!(w[1].top >= w[0].top + w[0].height);
        // Soft breaks happen after spaces.
        assert_eq!(text.chars().nth(w[0].end - 1), Some(' '));
    }
    let one = layout(&mut fs, text, 10_000.0);
    assert_eq!(one.lines.len(), 1);
}

#[test]
fn long_words_break_between_graphemes() {
    let mut fs = fs();
    let l = layout(&mut fs, &"x".repeat(200), 100.0);
    assert!(l.lines.len() > 1);
    assert!(l.width <= 100.0);
}

#[test]
fn newlines_start_lines() {
    let mut fs = fs();
    let l = layout(&mut fs, "ab\ncd\n", 1000.0);
    assert_eq!(l.lines.len(), 3);
    assert_eq!((l.lines[0].start, l.lines[0].last), (0, 2));
    assert_eq!((l.lines[1].start, l.lines[1].last), (3, 5));
    assert_eq!((l.lines[2].start, l.lines[2].last), (6, 6));
    assert_eq!(l.caret(6).0, 0.0);
    let empty = layout(&mut fs, "", 1000.0);
    assert_eq!(empty.lines.len(), 1);
    assert!(empty.height > 10.0);
}

#[test]
fn caret_and_hit_agree() {
    let mut fs = fs();
    let text = "Olá, você já viu 你好 αβγ? The quick brown fox jumps over the lazy dog.";
    let l = layout(&mut fs, text, 200.0);
    for i in 0..=l.len() {
        let (x, top, h) = l.caret(i);
        assert_eq!(l.hit(x, top + h / 2.0), i, "position {i}");
    }
}

#[test]
fn vertical_motion_keeps_the_column() {
    let mut fs = fs();
    let l = layout(&mut fs, "aaaaaaaaaa aaaaaaaaaa aaaaaaaaaa", 100.0);
    assert!(l.lines.len() >= 3);
    let i = l.lines[0].start + 3;
    let down = l.vertical(i, 1).unwrap();
    assert_eq!(l.line_of(down), 1);
    assert!((l.caret(down).0 - l.caret(i).0).abs() < 2.0);
    assert_eq!(l.vertical(down, -1), Some(i));
    assert_eq!(l.vertical(i, -1), None);
    let (s, e) = l.row_bounds(down);
    assert_eq!((s, e), (l.lines[1].start, l.lines[1].last));
}

#[test]
fn combining_marks_are_one_cursor_stop() {
    let mut fs = fs();
    let l = layout(&mut fs, "e\u{301}x", 1000.0);
    let (x0, top, h) = l.caret(0);
    let (x2, ..) = l.caret(2);
    assert!(x2 > x0);
    // Between the base and its mark there is no stop: hits go around it.
    for x in [x0, x2, l.caret(3).0] {
        assert_ne!(l.hit(x, top + h / 2.0), 1);
    }
}

#[test]
fn glyphs_sit_on_whole_pixel_baselines() {
    let mut fs = fs();
    let l = layout(&mut fs, "Hello\nworld", 1000.0);
    for g in &l.glyphs {
        assert_eq!(g.y, g.y.round());
    }
    let g = l.glyphs[0];
    let r = fs.raster(g.face, g.id, g.size, 0).unwrap();
    assert!(r.top > 8 && r.top <= 13, "cap height of H at 16px: {}", r.top);
    assert_eq!(r.alpha.len(), (r.width * r.height) as usize);
}

#[test]
fn backgrounds_cover_their_spans() {
    let mut fs = fs();
    let mut code = style(16.0);
    code.background = Some([1, 2, 3, 255]);
    let spans = [Span { text: "run ", style: style(16.0) }, Span { text: "code", style: code }, Span { text: " now", style: style(16.0) }];
    let l = TextLayout::new(&mut fs, &spans, 1000.0);
    assert_eq!(l.backgrounds.len(), 1);
    let r = l.backgrounds[0].rect;
    assert_eq!(r[0], l.caret(4).0);
    assert_eq!(r[2], l.caret(8).0);
}

#[test]
fn range_rects_cover_selected_lines() {
    let mut fs = fs();
    let l = layout(&mut fs, "ab\ncd\nef", 1000.0);
    assert_eq!(l.range_rects(0, 0), Vec::<[f32; 4]>::new());
    let one = l.range_rects(0, 1);
    assert_eq!(one.len(), 1);
    assert_eq!(one[0][0], 0.0);
    assert_eq!(one[0][2], l.caret(1).0);
    // From "b" to "d": the end of the first line, all of the second up to d.
    let r = l.range_rects(1, 4);
    assert_eq!(r.len(), 2);
    assert!(r[0][2] > l.caret(2).0, "the line break shows as selected");
    assert_eq!(r[1][0], 0.0);
    assert_eq!(r[1][2], l.caret(4).0);
}

#[test]
fn tabs_reach_tab_stops() {
    let mut fs = fs();
    let mono = SpanStyle { font: FontStyle { family: FamilyId::MONO, ..Default::default() }, size: 16.0, color: [255; 4], background: None, underline: false, strike: false };
    let l = TextLayout::new(&mut fs, &[Span { text: "\tx\nab\tx\n    x", style: mono }], 1000.0);
    let x_after_tab = l.caret(1).0;
    let space = l.caret(12).0 / 4.0;
    assert!(x_after_tab > 0.0);
    assert!((x_after_tab - 4.0 * space).abs() < 0.5, "{x_after_tab} vs {space}");
    // "ab\t" also ends at the first tab stop.
    assert!((l.caret(6).0 - x_after_tab).abs() < 0.5);
    // Tab stops as far apart as the layout says.
    let l = TextLayout::with_tab_width(&mut fs, &[Span { text: "\tx\nabc\tx", style: mono }], 1000.0, Align::Left, 8);
    assert!((l.caret(1).0 - 8.0 * space).abs() < 0.5, "{} vs {space}", l.caret(1).0);
    assert!((l.caret(7).0 - 8.0 * space).abs() < 0.5);
}

#[test]
fn decorations_follow_their_spans() {
    let mut fs = fs();
    let plain = style(16.0);
    let under = SpanStyle { underline: true, color: [1, 2, 3, 255], ..plain };
    let struck = SpanStyle { strike: true, ..plain };
    let l = TextLayout::new(&mut fs, &[Span { text: "ab", style: plain }, Span { text: "cd", style: under }, Span { text: "ef", style: struck }], 1000.0);
    assert_eq!(l.decorations.len(), 2);
    let (u, s) = (l.decorations[0], l.decorations[1]);
    let baseline = l.lines[0].baseline;
    assert_eq!((u.rect[0], u.rect[2]), (l.caret(2).0, l.caret(4).0));
    assert_eq!(u.color, [1, 2, 3, 255]);
    assert!(u.rect[1] >= baseline, "underline below the baseline");
    assert!(s.rect[3] < baseline, "strikethrough above the baseline");
    assert!(u.rect[3] > u.rect[1]);
}

#[test]
fn families_are_chosen_by_name() {
    let mut fs = fs();
    let mono = fs.family_id("Liberation Mono");
    assert_eq!(mono, FamilyId::MONO);
    let serif = fs.family_id("Liberation Serif");
    assert_eq!(fs.family_id("Liberation Serif"), serif);
    let f = fs.primary(FontStyle { family: serif, ..Default::default() });
    assert!(fs.family(f).contains("Serif"), "{}", fs.family(f));
}

#[test]
fn fallback_glyphs_do_not_make_lines_taller() {
    let mut fs = fs();
    let plain = layout(&mut fs, "a box", 1000.0);
    for t in ["\u{2610} a box", "\u{2611} done", "a 😀 b"] {
        let l = layout(&mut fs, t, 1000.0);
        assert_eq!(l.height, plain.height, "{t}");
    }
}

#[test]
fn justified_lines_fill_the_width_but_the_last() {
    let mut fs = fs();
    let text = "The quick brown fox jumps over the lazy dog and keeps running far away.";
    let spans = [Span { text, style: style(16.0) }];
    let left = TextLayout::new(&mut fs, &spans, 150.0);
    let l = TextLayout::aligned(&mut fs, &spans, 150.0, Align::Justify);
    assert!(l.lines.len() > 2);
    // The same lines, the wrapped ones reaching the width.
    let bounds = |l: &TextLayout| l.lines.iter().map(|l| (l.start, l.end, l.last, l.top)).collect::<Vec<_>>();
    assert_eq!(bounds(&l), bounds(&left));
    for line in &l.lines[..l.lines.len() - 1] {
        let end = l.caret(line.last).0;
        assert!((end - 150.0).abs() < 0.01, "{end}");
        assert_eq!(l.caret(line.start).0, 0.0);
    }
    // The last line is as on the left.
    let last = l.lines.last().unwrap();
    for i in last.start..=last.last {
        assert_eq!(l.caret(i).0, left.caret(i).0);
    }
    assert!(l.width <= 150.0 + 0.01);
    for i in 0..=l.len() {
        let (x, top, h) = l.caret(i);
        assert_eq!(l.hit(x, top + h / 2.0), i, "position {i}");
    }
    // Glyphs move with their characters.
    assert_eq!(l.glyphs.len(), left.glyphs.len());
    assert!(l.glyphs.iter().zip(&left.glyphs).any(|(j, g)| j.x > g.x + 1.0));
    // A line alone, and lines ended by newlines, stay on the left.
    for text in ["Alone on its line.", "One line.\nAnother one.\n"] {
        let spans = [Span { text, style: style(16.0) }];
        let (j, l) = (TextLayout::aligned(&mut fs, &spans, 1000.0, Align::Justify), TextLayout::new(&mut fs, &spans, 1000.0));
        assert!((0..=j.len()).all(|i| j.caret(i) == l.caret(i)));
    }
}

#[test]
fn justified_lines_keep_their_indent_and_no_break_spaces() {
    let mut fs = fs();
    let text = "  \u{2022}\u{a0}aaaa bbbb cccc dddd eeee ffff gggg hhhh";
    let spans = [Span { text, style: style(16.0) }];
    let left = TextLayout::new(&mut fs, &spans, 150.0);
    let l = TextLayout::aligned(&mut fs, &spans, 150.0, Align::Justify);
    assert!(l.lines.len() > 1);
    // Up to the first space between words, nothing moves.
    for i in 0..=5 {
        assert_eq!(l.caret(i).0, left.caret(i).0, "position {i}");
    }
    assert!(l.caret(9).0 > left.caret(9).0);
    // Monospace text keeps its columns.
    let mono = SpanStyle { font: FontStyle { family: FamilyId::MONO, ..Default::default() }, ..style(16.0) };
    let spans = [Span { text: "a b c d e f g h i j k l m n o p q r s t u v w x y z", style: mono }];
    let left = TextLayout::new(&mut fs, &spans, 150.0);
    let l = TextLayout::aligned(&mut fs, &spans, 150.0, Align::Justify);
    assert!(l.lines.len() > 1);
    assert!((0..=l.len()).all(|i| l.caret(i) == left.caret(i)));
}

#[test]
fn lines_leave_room_above_them_when_asked() {
    let mut fs = fs();
    let spans = [Span { text: "one\ntwo\nthree", style: style(16.0) }];
    let plain = TextLayout::new(&mut fs, &spans, 1000.0);
    let roomy = TextLayout::with_options(&mut fs, &spans, 1000.0, LayoutOptions { above: 10.0, ..LayoutOptions::default() });
    // Each line is 10 pixels further down than the one before it, as tall
    // as it was: the room is above its text, not in it.
    assert_eq!(roomy.lines.len(), 3);
    for (i, (a, b)) in plain.lines.iter().zip(&roomy.lines).enumerate() {
        assert_eq!(b.top, a.top + 10.0 * (i + 1) as f32);
        assert_eq!((b.height, b.baseline - b.top), (a.height, a.baseline - a.top));
    }
    assert_eq!(roomy.height, plain.height + 30.0);
    assert_eq!(roomy.caret(4).1, plain.caret(4).1 + 20.0);
    // A point in the room above a line hits that line.
    let two = &roomy.lines[1];
    assert_eq!(roomy.line_of(roomy.hit(0.0, two.top - 5.0)), 1);
    // Without room, as it always was.
    let none = TextLayout::with_options(&mut fs, &spans, 1000.0, LayoutOptions::default());
    assert_eq!(none.lines, plain.lines);
}
