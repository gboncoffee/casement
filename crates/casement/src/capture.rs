//! Screenshots: what a frame drew, drawn again into a texture of its own
//! and read back from the GPU as a picture (for an agent to look at).
//!
//! A window on the desktop draws it with its own renderer, in its surface's
//! format; the headless driver with a renderer of its own, on a GPU found
//! without any window, given every texture egui made (kept as egui sent
//! them, see [`Textures`]).

use std::collections::HashMap;

use egui::epaint::{ImageData, ImageDelta};
use egui::{ClippedPrimitive, Color32, ColorImage, TextureId, TextureOptions, TexturesDelta};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor, wgpu};

/// Draws `primitives` (of a frame `size` pixels large, at `ppp` pixels per
/// point) on `clear` into a texture of `format` (the renderer's), and reads
/// it back.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    ppp: f32,
    primitives: &[ClippedPrimitive],
    clear: Color32,
) -> Result<image::RgbaImage, String> {
    let [width, height] = size;
    if width == 0 || height == 0 {
        return Err("the window has no size to capture".into());
    }
    let extent = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("casement-capture"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let screen = ScreenDescriptor { size_in_pixels: size, pixels_per_point: ppp };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("casement-capture") });
    let commands = renderer.update_buffers(device, queue, &mut encoder, primitives, &screen);
    let [r, g, b, a] = clear.to_normalized_gamma_f32();
    {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("casement-capture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: r as f64, g: g as f64, b: b as f64, a: a as f64 }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            })
            .forget_lifetime();
        renderer.render(&mut pass, primitives, &screen);
    }
    // Rows of the copy are as long as the GPU wants them.
    let row = width * 4;
    let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("casement-capture"),
        size: padded as u64 * height as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(height) },
        },
        extent,
    );
    queue.submit(commands.into_iter().chain([encoder.finish()]));
    let (sender, receiver) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |r| {
        let _ = sender.send(r);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| format!("the GPU did not finish drawing: {e}"))?;
    receiver.recv().map_err(|e| e.to_string())?.map_err(|e| format!("cannot read what the GPU drew: {e}"))?;
    let bgra = matches!(format.remove_srgb_suffix(), wgpu::TextureFormat::Bgra8Unorm);
    let mut pixels = Vec::with_capacity((row * height) as usize);
    {
        let data = buffer.get_mapped_range(..).map_err(|e| e.to_string())?;
        for y in 0..height as usize {
            let line = &data[y * padded as usize..y * padded as usize + row as usize];
            for p in line.chunks_exact(4) {
                // Drawn opaque: the window's background is.
                let (r, b) = if bgra { (p[2], p[0]) } else { (p[0], p[2]) };
                pixels.extend_from_slice(&[r, p[1], b, 255]);
            }
        }
    }
    buffer.unmap();
    image::RgbaImage::from_raw(width, height, pixels).ok_or_else(|| "the picture read back has the wrong size".into())
}

/// A GPU found without any window, to draw screenshots of headless frames.
pub(crate) struct HeadlessGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// The format headless screenshots are drawn in (in gamma space, as egui
/// prefers it).
const HEADLESS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

impl HeadlessGpu {
    pub(crate) fn new() -> Result<HeadlessGpu, String> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .or_else(|_| {
                let fallback = wgpu::RequestAdapterOptions { force_fallback_adapter: true, ..Default::default() };
                pollster::block_on(instance.request_adapter(&fallback))
            })
            .map_err(|e| format!("no GPU to draw screenshots with (a software one, such as lavapipe, will do): {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("cannot use the GPU: {e}"))?;
        Ok(HeadlessGpu { device, queue })
    }

    /// Draws a frame given the textures it uses.
    pub(crate) fn render(&self, textures: &Textures, size: [u32; 2], ppp: f32, primitives: &[ClippedPrimitive], clear: Color32) -> Result<image::RgbaImage, String> {
        let mut renderer = Renderer::new(&self.device, HEADLESS_FORMAT, RendererOptions::default());
        for (id, (image, options)) in &textures.images {
            renderer.update_texture(&self.device, &self.queue, *id, &ImageDelta::full(image.clone(), *options));
        }
        render(&self.device, &self.queue, &mut renderer, HEADLESS_FORMAT, size, ppp, primitives, clear)
    }
}

/// Every texture egui made, as it is now: the changes it sent, frame by
/// frame, applied to copies of them.
#[derive(Default)]
pub(crate) struct Textures {
    images: HashMap<TextureId, (ColorImage, TextureOptions)>,
    /// Those freed by the last frame: gone once it is drawn.
    freed: Vec<TextureId>,
}

impl Textures {
    pub(crate) fn apply(&mut self, delta: &TexturesDelta) {
        for id in self.freed.drain(..) {
            self.images.remove(&id);
        }
        for (id, deltas) in &delta.set {
            for d in deltas {
                let ImageData::Color(image) = &d.image;
                match (d.pos, self.images.get_mut(id)) {
                    (Some([x, y]), Some((full, options))) => {
                        let ([w, h], width) = (image.resolution(), full.resolution()[0]);
                        for row in 0..h {
                            let to = (y + row) * width + x;
                            full.pixels_mut()[to..to + w].copy_from_slice(&image.pixels()[row * w..row * w + w]);
                        }
                        *options = d.options;
                    }
                    _ => {
                        self.images.insert(*id, ((**image).clone(), d.options));
                    }
                }
            }
        }
        self.freed.extend(delta.free.iter().copied());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textures_follow_what_egui_sends() {
        let id = TextureId::Managed(7);
        let mut textures = Textures::default();
        // As a frame's: applied, then cleared.
        let apply = |textures: &mut Textures, set: Option<ImageDelta>, free: bool| {
            let mut delta = TexturesDelta::default();
            delta.set.extend(set.map(|d| (id, [d].into_iter().collect())));
            if free {
                delta.free.insert(id);
            }
            textures.apply(&delta);
            delta.clear();
        };
        apply(&mut textures, Some(ImageDelta::full(ColorImage::filled([3, 2], Color32::RED), TextureOptions::NEAREST)), false);
        apply(&mut textures, Some(ImageDelta::partial([1, 1], ColorImage::filled([2, 1], Color32::BLUE), TextureOptions::LINEAR)), false);
        let (image, options) = &textures.images[&id];
        assert_eq!(*options, TextureOptions::LINEAR);
        assert_eq!(image.pixels(), [Color32::RED, Color32::RED, Color32::RED, Color32::RED, Color32::BLUE, Color32::BLUE]);
        // Freed, it stays until the next frame (the last one may still draw it).
        apply(&mut textures, None, true);
        assert!(textures.images.contains_key(&id));
        apply(&mut textures, None, false);
        assert!(!textures.images.contains_key(&id));
    }
}
