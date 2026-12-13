//! Pictures read from files (PNG, JPEG, GIF, WebP, BMP) as textures, read
//! again when their files change.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions, Vec2};

/// The largest side of a picture's texture, in pixels: larger pictures are
/// scaled down.
pub const MAX_TEXTURE: u32 = 2048;

/// Reads the picture of a file, at most `MAX_TEXTURE` pixels a side, with
/// its size in pixels as the file has it.
pub fn read_picture(path: &Path) -> Result<(ColorImage, [u32; 2]), String> {
    let img = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let img = img.decode().map_err(|e| e.to_string())?;
    let pixels = [img.width(), img.height()];
    let img = if img.width() > MAX_TEXTURE || img.height() > MAX_TEXTURE { img.thumbnail(MAX_TEXTURE, MAX_TEXTURE) } else { img };
    let rgba = img.to_rgba8();
    Ok((ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()), pixels))
}

/// The size a picture shows at, in points, from its size in pixels at
/// `ppp` pixels per point: as large as it is, at most `max`, keeping its
/// proportions.
pub fn fit(pixels: Vec2, ppp: f32, max: Vec2) -> Vec2 {
    let natural = pixels / ppp;
    if natural.x <= 0.0 || natural.y <= 0.0 {
        return Vec2::ZERO;
    }
    natural * (max.x / natural.x).min(max.y / natural.y).min(1.0)
}

/// What a file was when it was read: its size and when it changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    fn of(path: &Path) -> Option<Stamp> {
        let m = std::fs::metadata(path).ok()?;
        Some(Stamp { len: m.len(), modified: m.modified().ok() })
    }
}

/// The picture of a file, as read when it was as `stamp` says.
struct Picture {
    stamp: Option<Stamp>,
    /// Its texture and its size (`None`: the file does not read as one).
    texture: Option<(TextureHandle, Vec2)>,
    /// Its size in pixels as its file has it (its texture's may be smaller).
    pixels: [u32; 2],
}

/// Pictures by their files, each read once and again when its file
/// changes. Those an app no longer shows are let go with [`Pictures::retain`].
#[derive(Default)]
pub struct Pictures {
    pictures: HashMap<PathBuf, Picture>,
}

impl Pictures {
    pub fn new() -> Pictures {
        Pictures::default()
    }

    /// The texture of the picture at `path` and its size in pixels (`None`:
    /// it does not read), read again when its file changed.
    pub fn show(&mut self, ctx: &Context, path: &Path) -> Option<(TextureId, Vec2)> {
        let stamp = Stamp::of(path);
        if self.pictures.get(path).is_none_or(|p| p.stamp != stamp) {
            let read = read_picture(path).ok();
            let pixels = read.as_ref().map_or([0, 0], |(_, p)| *p);
            let texture = read.map(|(img, _)| {
                let size = Vec2::new(img.resolution()[0] as f32, img.resolution()[1] as f32);
                (ctx.load_texture(path.display().to_string(), img, TextureOptions::LINEAR), size)
            });
            self.pictures.insert(path.to_path_buf(), Picture { stamp, texture, pixels });
        }
        self.pictures[path].texture.as_ref().map(|(t, size)| (t.id(), *size))
    }

    /// The size in pixels of the picture at `path` as its file has it, if
    /// it was read and reads as one.
    pub fn pixels(&self, path: &Path) -> Option<[u32; 2]> {
        self.pictures.get(path).filter(|p| p.texture.is_some()).map(|p| p.pixels)
    }

    /// The size of the texture of the picture at `path`, if it reads.
    pub fn texture_size(&self, path: &Path) -> Option<Vec2> {
        self.pictures.get(path)?.texture.as_ref().map(|(_, size)| *size)
    }

    /// Keeps only the pictures whose files `keep` says.
    pub fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        self.pictures.retain(|p, _| keep(p));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_show_as_large_as_they_are_within_the_room() {
        // As large as it is (in points), at most as wide and as tall as
        // allowed, keeping its proportions.
        let column = Vec2::new(700.0, 480.0);
        assert_eq!(fit(Vec2::new(200.0, 100.0), 2.0, column), Vec2::new(100.0, 50.0));
        assert_eq!(fit(Vec2::new(1400.0, 700.0), 1.0, column), Vec2::new(700.0, 350.0));
        assert_eq!(fit(Vec2::new(100.0, 960.0), 1.0, column), Vec2::new(50.0, 480.0));
        assert_eq!(fit(Vec2::ZERO, 1.0, column), Vec2::ZERO);
        assert_eq!(fit(Vec2::new(4000.0, 1000.0), 1.0, Vec2::new(800.0, 600.0)), Vec2::new(800.0, 200.0));
    }

    #[test]
    fn pictures_are_read_again_when_their_files_change() {
        let dir = std::env::temp_dir().join(format!("casement-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.png");
        let ctx = Context::default();
        let mut pictures = Pictures::new();
        assert_eq!(pictures.show(&ctx, &path), None);
        assert_eq!(pictures.pixels(&path), None);
        image::RgbaImage::from_pixel(3000, 100, image::Rgba([255, 0, 0, 255])).save(&path).unwrap();
        assert!(pictures.show(&ctx, &path).is_some());
        // Its size as its file has it; its texture's, at most MAX_TEXTURE.
        assert_eq!(pictures.pixels(&path), Some([3000, 100]));
        assert_eq!(pictures.texture_size(&path), Some(Vec2::new(2048.0, 68.0)));
        image::RgbaImage::from_pixel(30, 20, image::Rgba([0, 0, 255, 255])).save(&path).unwrap();
        pictures.show(&ctx, &path);
        assert_eq!(pictures.pixels(&path), Some([30, 20]));
        pictures.retain(|_| false);
        assert_eq!(pictures.pixels(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
