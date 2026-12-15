//! `casement-text`: the typographic stack of casement.
//!
//! The same pipeline the desktop uses, independent of any GUI toolkit:
//!
//! - fontconfig picks font files, finds a fallback font for every character
//!   the requested one lacks, and dictates rendering options ([`fc`]);
//! - HarfRust (a port of HarfBuzz) shapes text into positioned glyphs;
//! - Unicode line breaking and grapheme segmentation lay text out in lines
//!   with cursor positions ([`layout`]);
//! - FreeType hints and rasterizes glyphs ([`FontSystem::raster`]).
//!
//! All coordinates are in physical pixels, y pointing down.

pub mod fc;
pub mod layout;

use std::borrow::Borrow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use fc::{FallbackList, Fontconfig, Hinting, RenderSettings, Request};
use freetype::face::LoadFlag;
use freetype::render_mode::RenderMode;
use harfrust::{Buffer, Direction, ShapeOptions, ShaperFont};

pub use layout::{Align, Background, LayoutOptions, Line, PlacedGlyph, Span, SpanStyle, TAB_WIDTH, TextLayout};

/// Font file contents shared by FreeType and HarfRust.
#[derive(Clone)]
struct Bytes(Arc<Vec<u8>>);

impl Borrow<[u8]> for Bytes {
    fn borrow(&self) -> &[u8] {
        &self.0
    }
}

/// A font family known to a [`FontSystem`] (see [`FontSystem::family`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FamilyId(u32);

impl FamilyId {
    /// The proportional family the font system was created with.
    pub const SANS: FamilyId = FamilyId(0);
    /// The monospace family the font system was created with.
    pub const MONO: FamilyId = FamilyId(1);
}

/// Style of text, resolved by fontconfig.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontStyle {
    pub family: FamilyId,
    pub bold: bool,
    pub italic: bool,
}

/// A loaded font face (one file, index and rendering settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(u32);

struct Face {
    family: String,
    file: PathBuf,
    settings: RenderSettings,
    ft: freetype::Face<Bytes>,
    hb: harfrust::Font,
    units_per_em: f32,
    ascender: f32,
    descender: f32,
    height: f32,
    underline_position: f32,
    underline_thickness: f32,
}

/// Vertical metrics of a face at a size, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    /// Distance from the baseline down to the center of an underline.
    pub underline_offset: f32,
    /// Distance from the baseline up to the center of a strikethrough line.
    pub strike_offset: f32,
    /// Thickness of underlines and strikethrough lines.
    pub line_thickness: f32,
}

/// A glyph out of the shaper, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct ShapedGlyph {
    pub id: u32,
    /// Index (in chars) of the first character the glyph represents.
    pub cluster: usize,
    pub advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
}

/// Coverage mask of a rendered glyph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterGlyph {
    /// Offset of the bitmap's left edge from the pen position.
    pub left: i32,
    /// Offset of the bitmap's top edge above the baseline.
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// One coverage byte per pixel, row major.
    pub alpha: Vec<u8>,
}

/// Number of horizontal sub-pixel positions a glyph is rendered at.
pub const SUBPIXEL_STEPS: u32 = 4;

/// Fonts, fallback lists and shaping/rasterization services.
pub struct FontSystem {
    fc: Fontconfig,
    ft: freetype::Library,
    /// Family names, indexed by [`FamilyId`].
    families: Vec<String>,
    /// Logical font resolution: a point is `dpi / 72` logical pixels.
    pub dpi: f32,
    faces: Vec<Face>,
    face_keys: HashMap<String, FaceId>,
    files: HashMap<PathBuf, Bytes>,
    lists: HashMap<FontStyle, FallbackList>,
    /// Face of each fallback candidate, once tried.
    loaded: HashMap<(FontStyle, usize), Option<FaceId>>,
    chars: HashMap<(FontStyle, char), FaceId>,
    primary: HashMap<FontStyle, FaceId>,
}

/// Characters that never need a glyph of their own when choosing a font.
fn is_ignorable(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
}

impl FontSystem {
    /// Font system with `sans` and `mono` as the families of proportional and
    /// monospace text.
    pub fn new(sans: &str, mono: &str) -> Result<FontSystem, String> {
        let fc = Fontconfig::new()?;
        let ft = freetype::Library::init().map_err(|e| format!("cannot initialize FreeType: {e}"))?;
        let mut fs = FontSystem {
            fc,
            ft,
            families: vec![sans.to_string(), mono.to_string()],
            dpi: font_dpi(),
            faces: vec![],
            face_keys: HashMap::new(),
            files: HashMap::new(),
            lists: HashMap::new(),
            loaded: HashMap::new(),
            chars: HashMap::new(),
            primary: HashMap::new(),
        };
        if fs.try_primary(FontStyle::default()).is_none() {
            return Err("no usable font installed".into());
        }
        Ok(fs)
    }

    /// The family named `name` (any family fontconfig knows; one that is not
    /// installed is replaced by fontconfig's closest match).
    pub fn family_id(&mut self, name: &str) -> FamilyId {
        if let Some(i) = self.families.iter().position(|f| f == name) {
            return FamilyId(i as u32);
        }
        self.families.push(name.to_string());
        FamilyId(self.families.len() as u32 - 1)
    }

    /// Pixels of a size in points, at `scale` physical pixels per logical one.
    pub fn px(&self, points: f32, scale: f32) -> f32 {
        points * self.dpi / 72.0 * scale
    }

    fn list(&mut self, style: FontStyle) -> &FallbackList {
        let family = self.families[style.family.0 as usize].clone();
        let fc = &self.fc;
        self.lists.entry(style).or_insert_with(|| fc.fallbacks(&Request { family, bold: style.bold, italic: style.italic }))
    }

    /// Face of fallback candidate `i`, loading it on first use.
    fn candidate(&mut self, style: FontStyle, i: usize) -> Option<FaceId> {
        if let Some(f) = self.loaded.get(&(style, i)) {
            return *f;
        }
        let face = self.list(style).font(i).and_then(|m| self.load(m));
        self.loaded.insert((style, i), face);
        face
    }

    fn load(&mut self, m: fc::FontMatch) -> Option<FaceId> {
        let key = format!("{}#{}#{:?}", m.file.display(), m.index, m.settings);
        if let Some(&id) = self.face_keys.get(&key) {
            return Some(id);
        }
        let bytes = match self.files.get(&m.file) {
            Some(b) => b.clone(),
            None => {
                let b = Bytes(Arc::new(std::fs::read(&m.file).ok()?));
                self.files.insert(m.file.clone(), b.clone());
                b
            }
        };
        let ft = self.ft.new_memory_face2(bytes.clone(), m.index as isize).ok()?;
        if !ft.is_scalable() {
            return None;
        }
        // Fontconfig (like FreeType) encodes a named instance of a variable
        // font in the high bits of the index, counting from 1.
        let blob = harfrust::font::Blob::from(bytes.0.clone() as Arc<dyn AsRef<[u8]> + Send + Sync>);
        let mut hb = harfrust::Font::new(blob, m.index & 0xffff)?;
        if m.index >> 16 > 0 {
            hb = hb.instance_builder().named_instance((m.index >> 16) - 1).build();
        }
        let units_per_em = ft.em_size() as f32;
        let (ascender, descender, height) = (ft.ascender() as f32, ft.descender() as f32, ft.height() as f32);
        let underline_position = ft.underline_position() as f32;
        let underline_thickness = ft.underline_thickness() as f32;
        let id = FaceId(self.faces.len() as u32);
        self.faces.push(Face {
            family: m.family,
            file: m.file,
            settings: m.settings,
            ft,
            hb,
            units_per_em,
            ascender,
            descender,
            height,
            underline_position,
            underline_thickness,
        });
        self.face_keys.insert(key, id);
        Some(id)
    }

    fn try_primary(&mut self, style: FontStyle) -> Option<FaceId> {
        if let Some(&f) = self.primary.get(&style) {
            return Some(f);
        }
        let n = self.list(style).len();
        let f = (0..n).find_map(|i| self.candidate(style, i))?;
        self.primary.insert(style, f);
        Some(f)
    }

    /// The font fontconfig picks for `style`.
    pub fn primary(&mut self, style: FontStyle) -> FaceId {
        self.try_primary(style).or_else(|| self.try_primary(FontStyle::default())).expect("checked in new")
    }

    /// Font to show a grapheme cluster: the requested font if it has all the
    /// characters, else the font fontconfig picks for the first one, else
    /// the first font (in fontconfig's order for `style`) that has them all.
    /// Graphemes no font covers use the primary font, which draws its
    /// "missing glyph" box.
    pub fn face_for(&mut self, style: FontStyle, grapheme: &str) -> FaceId {
        let mut needed = grapheme.chars().filter(|&c| !is_ignorable(c));
        let Some(first) = needed.next() else { return self.primary(style) };
        let single = needed.next().is_none();
        if single && let Some(&f) = self.chars.get(&(style, first)) {
            return f;
        }
        let primary = self.primary(style);
        let found = if self.has_all(primary, grapheme) {
            Some(primary)
        } else {
            let family = self.families[style.family.0 as usize].clone();
            let req = Request { family, bold: style.bold, italic: style.italic };
            match self.fc.match_char(&req, first).and_then(|m| self.load(m)) {
                Some(f) if self.has_all(f, grapheme) => Some(f),
                _ => {
                    let n = self.list(style).len();
                    let mut found = None;
                    for i in 0..n {
                        let list = &self.lists[&style];
                        if grapheme.chars().filter(|&c| !is_ignorable(c)).all(|c| list.covers(i, c))
                            && let Some(f) = self.candidate(style, i)
                        {
                            found = Some(f);
                            break;
                        }
                    }
                    found
                }
            }
        };
        let f = found.unwrap_or(primary);
        if single {
            self.chars.insert((style, first), f);
        }
        f
    }

    /// Whether a face has glyphs for every character of `text` that needs one.
    fn has_all(&self, face: FaceId, text: &str) -> bool {
        let f = &self.faces[face.0 as usize].ft;
        text.chars().filter(|&c| !is_ignorable(c)).all(|c| f.get_char_index(c as usize).is_some_and(|g| g != 0))
    }

    /// Family name of a face.
    pub fn family(&self, face: FaceId) -> &str {
        &self.faces[face.0 as usize].family
    }

    /// File of a face.
    pub fn file(&self, face: FaceId) -> &std::path::Path {
        &self.faces[face.0 as usize].file
    }

    /// Rendering settings fontconfig chose for a face.
    pub fn settings(&self, face: FaceId) -> RenderSettings {
        self.faces[face.0 as usize].settings
    }

    /// Vertical metrics of a face at `size` pixels.
    pub fn metrics(&self, face: FaceId, size: f32) -> Metrics {
        let f = &self.faces[face.0 as usize];
        let k = size / f.units_per_em;
        let ascent = f.ascender * k;
        let descent = -f.descender * k;
        // Fonts without underline metrics get typical values.
        let em = f.units_per_em;
        let thickness = if f.underline_thickness > 0.0 { f.underline_thickness } else { em / 14.0 };
        let underline = if f.underline_position < 0.0 { -f.underline_position } else { em / 8.0 };
        Metrics {
            ascent,
            descent,
            line_gap: (f.height * k - ascent - descent).max(0.0),
            underline_offset: underline * k,
            strike_offset: em * 0.27 * k,
            line_thickness: (thickness * k).max(1.0),
        }
    }

    /// Shapes `text` (characters with their indices) with one face, left to
    /// right.
    pub fn shape(&self, face: FaceId, size: f32, text: &[(char, usize)]) -> Vec<ShapedGlyph> {
        let f = &self.faces[face.0 as usize];
        let mut buffer = Buffer::new();
        for &(c, i) in text {
            buffer.push(c as u32, i as u32);
        }
        buffer.guess_segment_properties();
        // Bidirectional text is not supported yet: everything runs left to right.
        buffer.set_direction(Direction::LeftToRight);
        let shaper = ShaperFont::new(&f.hb);
        if harfrust::shape(&shaper, &mut buffer, ShapeOptions::new()).is_err() {
            return vec![];
        }
        let k = size / f.units_per_em;
        buffer
            .glyph_infos()
            .iter()
            .zip(buffer.glyph_positions())
            .map(|(info, pos)| ShapedGlyph {
                id: info.glyph_id,
                cluster: info.cluster as usize,
                advance: pos.x_advance as f32 * k,
                x_offset: pos.x_offset as f32 * k,
                y_offset: pos.y_offset as f32 * k,
            })
            .collect()
    }

    /// Renders a glyph at `size` pixels, shifted right by
    /// `subpixel / SUBPIXEL_STEPS` of a pixel, with the face's hinting,
    /// antialiasing and synthetic styles. `None` for glyphs without ink.
    pub fn raster(&self, face: FaceId, glyph: u32, size: f32, subpixel: u32) -> Option<RasterGlyph> {
        let f = &self.faces[face.0 as usize];
        let s = f.settings;
        f.ft.set_char_size((size * 64.0).round() as isize, 0, 72, 72).ok()?;
        let [xx, xy, yx, yy] = s.matrix.unwrap_or([1.0, 0.0, 0.0, 1.0]);
        let fixed = |v: f64| (v * 65536.0).round() as freetype::ffi::FT_Fixed;
        let mut matrix = freetype::Matrix { xx: fixed(xx), xy: fixed(xy), yx: fixed(yx), yy: fixed(yy) };
        let mut delta = freetype::Vector { x: (subpixel % SUBPIXEL_STEPS * 64 / SUBPIXEL_STEPS) as _, y: 0 };
        f.ft.set_transform(&mut matrix, &mut delta);
        let mut flags = match s.hinting {
            Hinting::None => LoadFlag::NO_HINTING,
            Hinting::Slight => LoadFlag::TARGET_LIGHT,
            Hinting::Medium | Hinting::Full => LoadFlag::TARGET_NORMAL,
        };
        if !s.antialias && s.hinting != Hinting::None {
            flags = LoadFlag::TARGET_MONO;
        }
        if s.autohint {
            flags |= LoadFlag::FORCE_AUTOHINT;
        }
        flags |= LoadFlag::NO_BITMAP;
        f.ft.load_glyph(glyph, flags).ok()?;
        let slot = f.ft.glyph();
        if s.embolden {
            unsafe { freetype::ffi::FT_GlyphSlot_Embolden(f.ft.raw().glyph) };
        }
        slot.render_glyph(if s.antialias { RenderMode::Normal } else { RenderMode::Mono }).ok()?;
        let bitmap = slot.bitmap();
        let (w, h) = (bitmap.width().max(0) as u32, bitmap.rows().max(0) as u32);
        if w == 0 || h == 0 {
            return None;
        }
        let pitch = bitmap.pitch();
        let buf = bitmap.buffer();
        let mono = matches!(bitmap.pixel_mode(), Ok(freetype::bitmap::PixelMode::Mono));
        let mut alpha = Vec::with_capacity((w * h) as usize);
        for y in 0..h as i32 {
            let row = if pitch >= 0 { y * pitch } else { (h as i32 - 1 - y) * -pitch } as usize;
            for x in 0..w as usize {
                alpha.push(if mono {
                    if buf[row + x / 8] & (0x80 >> (x % 8)) != 0 { 255 } else { 0 }
                } else {
                    buf[row + x]
                });
            }
        }
        Some(RasterGlyph { left: slot.bitmap_left(), top: slot.bitmap_top(), width: w, height: h, alpha })
    }
}

/// Font resolution configured for the desktop (`Xft.dpi`), or the usual 96.
fn font_dpi() -> f32 {
    std::process::Command::new("xrdb")
        .arg("-query")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("Xft.dpi:").and_then(|v| v.trim().parse().ok())))
        .unwrap_or(96.0)
}
