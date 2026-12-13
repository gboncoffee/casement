//! Thin safe layer over fontconfig, loaded at run time (`dlopen`).
//!
//! Fontconfig decides which file provides a family and style, which fonts
//! cover a character the requested font lacks, and how glyphs must be
//! rendered (hinting, antialiasing, synthetic oblique and bold), exactly as
//! for every other application of the desktop.

use std::ffi::{CStr, CString, c_int};
use std::path::PathBuf;
use std::ptr;

use fontconfig_sys::constants::*;
use fontconfig_sys::statics::{LIB, LIB_RESULT};
use fontconfig_sys::*;

/// How much the hinter may move outlines (`hintstyle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hinting {
    None,
    Slight,
    Medium,
    Full,
}

/// Rendering options fontconfig selected for a font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderSettings {
    pub antialias: bool,
    pub hinting: Hinting,
    pub autohint: bool,
    /// Synthetic transformation (`xx, xy, yx, yy`), for instance an oblique
    /// slant when the family has no italic.
    pub matrix: Option<[f64; 4]>,
    /// Synthetic bold when the family has no bold.
    pub embolden: bool,
}

impl Default for RenderSettings {
    fn default() -> Self {
        RenderSettings { antialias: true, hinting: Hinting::Slight, autohint: false, matrix: None, embolden: false }
    }
}

/// A font file chosen by fontconfig, with the settings to render it.
#[derive(Clone, Debug, PartialEq)]
pub struct FontMatch {
    pub file: PathBuf,
    pub index: u32,
    pub family: String,
    pub settings: RenderSettings,
}

/// What the text asks for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Request {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
}

/// Owned `FcPattern`.
struct Pattern(*mut FcPattern);

impl Drop for Pattern {
    fn drop(&mut self) {
        unsafe { (LIB.FcPatternDestroy)(self.0) }
    }
}

impl Pattern {
    fn string(&self, key: &CStr) -> Option<String> {
        get_string(self.0, key)
    }
}

fn get_string(p: *mut FcPattern, key: &CStr) -> Option<String> {
    let mut s: *mut FcChar8 = ptr::null_mut();
    let r = unsafe { (LIB.FcPatternGetString)(p, key.as_ptr(), 0, &mut s) };
    (r == FcResultMatch && !s.is_null()).then(|| unsafe { CStr::from_ptr(s as *const _) }.to_string_lossy().into_owned())
}

fn get_int(p: *mut FcPattern, key: &CStr) -> Option<c_int> {
    let mut v: c_int = 0;
    (unsafe { (LIB.FcPatternGetInteger)(p, key.as_ptr(), 0, &mut v) } == FcResultMatch).then_some(v)
}

fn get_bool(p: *mut FcPattern, key: &CStr) -> Option<bool> {
    let mut v: FcBool = 0;
    (unsafe { (LIB.FcPatternGetBool)(p, key.as_ptr(), 0, &mut v) } == FcResultMatch).then_some(v != 0)
}

fn get_matrix(p: *mut FcPattern, key: &CStr) -> Option<[f64; 4]> {
    let mut m: *mut FcMatrix = ptr::null_mut();
    if unsafe { (LIB.FcPatternGetMatrix)(p, key.as_ptr(), 0, &mut m) } != FcResultMatch || m.is_null() {
        return None;
    }
    let m = unsafe { *m };
    Some([m.xx, m.xy, m.yx, m.yy])
}

fn settings_of(p: *mut FcPattern) -> RenderSettings {
    let d = RenderSettings::default();
    let hinting_on = get_bool(p, FC_HINTING).unwrap_or(true);
    let hinting = match get_int(p, FC_HINT_STYLE) {
        _ if !hinting_on => Hinting::None,
        Some(FC_HINT_NONE) => Hinting::None,
        Some(FC_HINT_SLIGHT) => Hinting::Slight,
        Some(FC_HINT_MEDIUM) => Hinting::Medium,
        Some(FC_HINT_FULL) => Hinting::Full,
        _ => d.hinting,
    };
    let matrix = get_matrix(p, FC_MATRIX).filter(|m| *m != [1.0, 0.0, 0.0, 1.0]);
    RenderSettings {
        antialias: get_bool(p, FC_ANTIALIAS).unwrap_or(d.antialias),
        hinting,
        autohint: get_bool(p, FC_AUTOHINT).unwrap_or(false),
        matrix,
        embolden: get_bool(p, FC_EMBOLDEN).unwrap_or(false),
    }
}

fn font_match(p: &Pattern) -> Option<FontMatch> {
    Some(FontMatch {
        file: PathBuf::from(p.string(FC_FILE)?),
        index: get_int(p.0, FC_INDEX).unwrap_or(0).max(0) as u32,
        family: p.string(FC_FAMILY).unwrap_or_default(),
        settings: settings_of(p.0),
    })
}

/// A font of a fallback list: its charset is checked before the file is opened.
struct Candidate {
    pattern: *mut FcPattern,
    charset: *mut FcCharSet,
}

/// Fonts able to show text of a request, best first.
pub struct FallbackList {
    request: Pattern,
    set: *mut FcFontSet,
    candidates: Vec<Candidate>,
}

impl Drop for FallbackList {
    fn drop(&mut self) {
        unsafe { (LIB.FcFontSetDestroy)(self.set) }
    }
}

impl FallbackList {
    pub fn len(&self) -> usize {
        self.candidates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    /// Whether candidate `i` has a glyph for `c`.
    pub fn covers(&self, i: usize, c: char) -> bool {
        let cs = self.candidates[i].charset;
        !cs.is_null() && unsafe { (LIB.FcCharSetHasChar)(cs, c as FcChar32) } != 0
    }

    /// File and rendering settings of candidate `i`, with the request's
    /// rules for this font applied (`FcFontRenderPrepare`).
    pub fn font(&self, i: usize) -> Option<FontMatch> {
        let p = unsafe { (LIB.FcFontRenderPrepare)(ptr::null_mut(), self.request.0, self.candidates[i].pattern) };
        if p.is_null() {
            return None;
        }
        font_match(&Pattern(p))
    }
}

/// Handle to the fontconfig library.
pub struct Fontconfig(());

impl Fontconfig {
    /// Loads `libfontconfig` and the system configuration.
    pub fn new() -> Result<Fontconfig, String> {
        if let Err(e) = &*LIB_RESULT {
            return Err(format!("cannot load fontconfig: {e}"));
        }
        if unsafe { (LIB.FcInit)() } == 0 {
            return Err("fontconfig failed to initialize".into());
        }
        Ok(Fontconfig(()))
    }

    fn pattern(&self, req: &Request) -> Pattern {
        self.pattern_with(req, None)
    }

    /// Pattern for `req`, optionally asking for a font that has `c` (and is
    /// not a color font).
    fn pattern_with(&self, req: &Request, c: Option<char>) -> Pattern {
        let family = CString::new(req.family.as_str()).unwrap_or_default();
        unsafe {
            let p = (LIB.FcPatternCreate)();
            if let Some(c) = c {
                let cs = (LIB.FcCharSetCreate)();
                (LIB.FcCharSetAddChar)(cs, c as FcChar32);
                (LIB.FcPatternAddCharSet)(p, FC_CHARSET.as_ptr(), cs);
                (LIB.FcCharSetDestroy)(cs);
                (LIB.FcPatternAddBool)(p, FC_COLOR.as_ptr(), 0);
            }
            (LIB.FcPatternAddString)(p, FC_FAMILY.as_ptr(), family.as_ptr() as *const FcChar8);
            let weight = if req.bold { FC_WEIGHT_BOLD } else { FC_WEIGHT_REGULAR };
            (LIB.FcPatternAddInteger)(p, FC_WEIGHT.as_ptr(), weight);
            let slant = if req.italic { FC_SLANT_ITALIC } else { FC_SLANT_ROMAN };
            (LIB.FcPatternAddInteger)(p, FC_SLANT.as_ptr(), slant);
            (LIB.FcConfigSubstitute)(ptr::null_mut(), p, FcMatchPattern);
            (LIB.FcDefaultSubstitute)(p);
            Pattern(p)
        }
    }

    /// The font fontconfig picks for `req` when the text contains `c`
    /// (what `fc-match "family:charset=…"` answers), if it really has `c`
    /// and can be drawn as outlines.
    pub fn match_char(&self, req: &Request, c: char) -> Option<FontMatch> {
        let pattern = self.pattern_with(req, Some(c));
        let mut result: FcResult = 0;
        let p = unsafe { (LIB.FcFontMatch)(ptr::null_mut(), pattern.0, &mut result) };
        if p.is_null() {
            return None;
        }
        let p = Pattern(p);
        let mut charset: *mut FcCharSet = ptr::null_mut();
        unsafe { (LIB.FcPatternGetCharSet)(p.0, FC_CHARSET.as_ptr(), 0, &mut charset) };
        let covers = !charset.is_null() && unsafe { (LIB.FcCharSetHasChar)(charset, c as FcChar32) } != 0;
        if !covers || get_bool(p.0, FC_COLOR).unwrap_or(false) || !get_bool(p.0, FC_OUTLINE).unwrap_or(true) {
            return None;
        }
        font_match(&p)
    }

    /// Every installed font, ordered by how well it fits `req`
    /// (`FcFontSort`). Color-only and bitmap-only fonts are left out: the
    /// renderer draws scalable outlines.
    pub fn fallbacks(&self, req: &Request) -> FallbackList {
        let request = self.pattern(req);
        let mut result: FcResult = 0;
        let set = unsafe { (LIB.FcFontSort)(ptr::null_mut(), request.0, 1, ptr::null_mut(), &mut result) };
        let mut candidates = vec![];
        if !set.is_null() {
            let s = unsafe { &*set };
            for i in 0..s.nfont.max(0) as usize {
                let p = unsafe { *s.fonts.add(i) };
                if get_bool(p, FC_COLOR).unwrap_or(false) || !get_bool(p, FC_OUTLINE).unwrap_or(true) {
                    continue;
                }
                let mut charset: *mut FcCharSet = ptr::null_mut();
                unsafe { (LIB.FcPatternGetCharSet)(p, FC_CHARSET.as_ptr(), 0, &mut charset) };
                candidates.push(Candidate { pattern: p, charset });
            }
        }
        FallbackList { request, set, candidates }
    }
}
