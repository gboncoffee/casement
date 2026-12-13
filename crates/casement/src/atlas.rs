//! Glyph atlas: glyphs rendered by `casement-text` are packed into one egui
//! texture and drawn as textured quads, one texel per physical pixel.

use std::collections::HashMap;

use egui::{self, Color32, ColorImage, Mesh, Pos2, Rect, TextureHandle, TextureOptions, pos2, vec2};
use casement_text::{FaceId, FontSystem, SUBPIXEL_STEPS, TextLayout};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    face: FaceId,
    glyph: u32,
    size: u32,
    subpixel: u32,
}

#[derive(Clone, Copy)]
struct Slot {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    left: i32,
    top: i32,
}

pub struct Atlas {
    texture: Option<TextureHandle>,
    size: u32,
    /// Coverage of every texel, kept to re-upload when the atlas grows.
    pixels: Vec<u8>,
    slots: HashMap<Key, Option<Slot>>,
    /// Shelf packing: current row origin and height.
    cursor: (u32, u32),
    row_height: u32,
    /// Regions written since the last upload.
    dirty: Vec<(u32, u32, u32, u32)>,
    resized: bool,
}

const PADDING: u32 = 1;

impl Atlas {
    pub fn new() -> Atlas {
        let size = 2048;
        Atlas {
            texture: None,
            size,
            pixels: vec![0; (size * size) as usize],
            slots: HashMap::new(),
            cursor: (PADDING, PADDING),
            row_height: 0,
            dirty: vec![],
            resized: true,
        }
    }

    fn allocate(&mut self, w: u32, h: u32) -> (u32, u32) {
        loop {
            if self.cursor.0 + w + PADDING > self.size {
                self.cursor = (PADDING, self.cursor.1 + self.row_height + PADDING);
                self.row_height = 0;
            }
            if self.cursor.1 + h + PADDING <= self.size && w + 2 * PADDING <= self.size {
                let at = self.cursor;
                self.cursor.0 += w + PADDING;
                self.row_height = self.row_height.max(h);
                return at;
            }
            self.grow();
        }
    }

    /// Doubles the atlas, keeping the glyphs where they are.
    fn grow(&mut self) {
        let old = self.size;
        let size = old * 2;
        let mut pixels = vec![0; (size * size) as usize];
        for y in 0..old {
            let (from, to) = ((y * old) as usize, (y * size) as usize);
            pixels[to..to + old as usize].copy_from_slice(&self.pixels[from..from + old as usize]);
        }
        self.pixels = pixels;
        self.size = size;
        self.resized = true;
    }

    fn slot(&mut self, fs: &FontSystem, key: Key) -> Option<Slot> {
        if let Some(s) = self.slots.get(&key) {
            return *s;
        }
        let slot = fs.raster(key.face, key.glyph, f32::from_bits(key.size), key.subpixel).map(|r| {
            let (x, y) = self.allocate(r.width, r.height);
            for row in 0..r.height {
                let to = ((y + row) * self.size + x) as usize;
                let from = (row * r.width) as usize;
                self.pixels[to..to + r.width as usize].copy_from_slice(&r.alpha[from..from + r.width as usize]);
            }
            self.dirty.push((x, y, r.width, r.height));
            Slot { x, y, w: r.width, h: r.height, left: r.left, top: r.top }
        });
        self.slots.insert(key, slot);
        slot
    }

    fn image(&self, x: u32, y: u32, w: u32, h: u32) -> ColorImage {
        let mut out = Vec::with_capacity((w * h) as usize);
        for row in y..y + h {
            let start = (row * self.size + x) as usize;
            out.extend(self.pixels[start..start + w as usize].iter().map(|&a| Color32::from_rgba_premultiplied(a, a, a, a)));
        }
        ColorImage::new([w as usize, h as usize], out)
    }

    /// Sends new glyphs to the GPU. Call once per frame, after `mesh`.
    pub fn upload(&mut self, ctx: &egui::Context) {
        let options = TextureOptions::NEAREST;
        if self.resized || self.texture.is_none() {
            let image = self.image(0, 0, self.size, self.size);
            match &mut self.texture {
                Some(t) => t.set(image, options),
                None => self.texture = Some(ctx.load_texture("casement-glyphs", image, options)),
            }
            self.resized = false;
            self.dirty.clear();
            return;
        }
        let dirty = std::mem::take(&mut self.dirty);
        let images: Vec<_> = dirty.into_iter().map(|(x, y, w, h)| ([x as usize, y as usize], self.image(x, y, w, h))).collect();
        if let Some(t) = &mut self.texture {
            for (at, image) in images {
                t.set_partial(at, image, options);
            }
        }
    }

    /// Quads for the glyphs of `layout`, whose top-left corner is at
    /// `origin` (in points, on a physical pixel). `ppp` is pixels per point.
    pub fn mesh(&mut self, fs: &FontSystem, ctx: &egui::Context, layout: &TextLayout, origin: Pos2, ppp: f32) -> Mesh {
        if self.texture.is_none() {
            self.upload(ctx);
        }
        let id = self.texture.as_ref().map(|t| t.id()).unwrap_or_default();
        let mut mesh = Mesh::with_texture(id);
        let (ox, oy) = ((origin.x * ppp).round(), (origin.y * ppp).round());
        let mut quads = vec![];
        for g in &layout.glyphs {
            let x = ox + g.x;
            let whole = x.floor();
            let subpixel = (((x - whole) * SUBPIXEL_STEPS as f32).round() as u32).min(SUBPIXEL_STEPS);
            let (whole, subpixel) = if subpixel == SUBPIXEL_STEPS { (whole + 1.0, 0) } else { (whole, subpixel) };
            let key = Key { face: g.face, glyph: g.id, size: g.size.to_bits(), subpixel };
            let Some(s) = self.slot(fs, key) else { continue };
            let px = whole + s.left as f32;
            let py = oy + g.y - s.top as f32;
            let [r, gr, b, a] = g.color;
            quads.push((px, py, s, Color32::from_rgba_unmultiplied(r, gr, b, a)));
        }
        // UVs are computed after all glyphs are in, as the atlas may grow.
        let size = self.size as f32;
        for (px, py, s, color) in quads {
            let rect = Rect::from_min_size(pos2(px / ppp, py / ppp), vec2(s.w as f32 / ppp, s.h as f32 / ppp));
            let uv = Rect::from_min_size(pos2(s.x as f32 / size, s.y as f32 / size), vec2(s.w as f32 / size, s.h as f32 / size));
            mesh.add_rect_with_uv(rect, uv, color);
        }
        mesh
    }
}
