//! Look of the windows: Liberation fonts and the Tomorrow Night Bright palette.

use egui::{self, Color32, CornerRadius, Shadow, Stroke, Theme, Visuals};

/// Tomorrow Night Bright (complete palette, not every color is used yet).
#[allow(dead_code)]
pub mod palette {
    use egui::Color32;

    pub const BACKGROUND: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
    pub const CURRENT_LINE: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
    pub const SELECTION: Color32 = Color32::from_rgb(0x42, 0x42, 0x42);
    pub const FOREGROUND: Color32 = Color32::from_rgb(0xea, 0xea, 0xea);
    pub const COMMENT: Color32 = Color32::from_rgb(0x96, 0x98, 0x96);
    pub const RED: Color32 = Color32::from_rgb(0xd5, 0x4e, 0x53);
    pub const ORANGE: Color32 = Color32::from_rgb(0xe7, 0x8c, 0x45);
    pub const YELLOW: Color32 = Color32::from_rgb(0xe7, 0xc5, 0x47);
    pub const GREEN: Color32 = Color32::from_rgb(0xb9, 0xca, 0x4a);
    pub const AQUA: Color32 = Color32::from_rgb(0x70, 0xc0, 0xb1);
    pub const BLUE: Color32 = Color32::from_rgb(0x7a, 0xa6, 0xda);
    pub const PURPLE: Color32 = Color32::from_rgb(0xc3, 0x97, 0xd8);
    /// Slightly lifted background, for code.
    pub const SURFACE: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
    /// Background of a window's chrome (bars, panels, menus, popups),
    /// between the content's and the current line's.
    pub const CHROME: Color32 = Color32::from_rgb(0x1d, 0x1d, 0x1d);
}

use palette::*;

/// Families of all the text of a window (rendered by `casement-text`).
pub const SANS: &str = "Liberation Sans";
pub const MONO: &str = "Liberation Mono";

/// Size of a window's own text (menus, bars, panels), in points: the
/// usual size of a desktop's interface.
pub const UI_POINTS: f32 = 10.0;

/// Height of the items of menus, in points.
pub const MENU_ITEM_HEIGHT: f32 = 20.0;

/// The 16 colors of a terminal, as the palette has them: black, red,
/// green, yellow, blue, magenta, cyan and white, then their bright ones.
const ANSI: [Color32; 16] = [
    BACKGROUND, RED, GREEN, YELLOW, BLUE, PURPLE, AQUA, FOREGROUND,
    COMMENT, RED, GREEN, YELLOW, BLUE, PURPLE, AQUA, Color32::WHITE,
];

/// A color of xterm's 256, by its index: its first 16 as the palette has
/// them, the others as xterm has them (a cube of 6 × 6 × 6, then grays).
pub fn xterm(n: u8) -> Color32 {
    match n {
        0..16 => ANSI[n as usize],
        16..232 => {
            let level = |k: u8| if k == 0 { 0 } else { 55 + 40 * k };
            let n = n - 16;
            Color32::from_rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        _ => {
            let gray = 8 + 10 * (n - 232);
            Color32::from_rgb(gray, gray, gray)
        }
    }
}

/// Installs the color scheme and the spacing of a window's parts.
pub fn install(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.set_visuals_of(Theme::Dark, visuals());
    ctx.style_mut_of(Theme::Dark, |style| {
        // Lines of text follow one another as closely as the lines of one
        // paragraph: no space between rows, rows no taller than a line (an
        // app spaces its content itself).
        let s = &mut style.spacing;
        s.item_spacing.y = 0.0;
        s.interact_size.y = 16.0;
        s.button_padding.y = 2.0;
    });
}

fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.override_text_color = Some(FOREGROUND);
    v.weak_text_color = Some(COMMENT);
    v.hyperlink_color = BLUE;
    v.faint_bg_color = SURFACE;
    v.extreme_bg_color = SURFACE;
    v.warn_fg_color = ORANGE;
    v.error_fg_color = RED;
    // Content is drawn on `BACKGROUND` (a central panel's frame filled with it).
    v.window_fill = CHROME;
    v.panel_fill = CHROME;
    v.window_stroke = Stroke::new(1.0, SELECTION);
    v.window_shadow = Shadow::NONE;
    v.popup_shadow = Shadow::NONE;
    v.selection.bg_fill = SELECTION;
    v.selection.stroke = Stroke::new(1.0, FOREGROUND);
    v.text_cursor.stroke = Stroke::new(2.0, FOREGROUND);

    let w = &mut v.widgets;
    for (wv, bg, stroke) in [
        (&mut w.noninteractive, BACKGROUND, CURRENT_LINE),
        (&mut w.inactive, CURRENT_LINE, CURRENT_LINE),
        (&mut w.hovered, SELECTION, COMMENT),
        (&mut w.active, SELECTION, AQUA),
        (&mut w.open, CURRENT_LINE, SELECTION),
    ] {
        wv.bg_fill = bg;
        wv.weak_bg_fill = bg;
        wv.bg_stroke = Stroke::new(1.0, stroke);
        wv.fg_stroke = Stroke::new(1.0, FOREGROUND);
        wv.corner_radius = CornerRadius::same(3);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xterm_colors_are_the_palette_s_then_xterm_s() {
        assert_eq!(xterm(4), BLUE);
        assert_eq!(xterm(8), COMMENT);
        assert_eq!(xterm(15), Color32::WHITE);
        assert_eq!(xterm(196), Color32::from_rgb(255, 0, 0));
        assert_eq!(xterm(232), Color32::from_rgb(8, 8, 8));
        assert_eq!(xterm(255), Color32::from_rgb(238, 238, 238));
    }
}
