//! Pure CPU scene foundation; no capture, rasterization, effects, or GPU ownership.
#![allow(dead_code)]
pub mod chat_feed;
pub mod twitch_alerts;
use crate::config::{Canvas, Countdown, Mask, Scene, Source, SourceKind, contain};
use anyhow::{Result, ensure};
use platform_windows::CapturedVideo;
use std::{collections::HashMap, path::Path, sync::Arc};

pub fn image_size(path: &Path) -> Option<(u32, u32)> {
    image::image_dimensions(path).ok()
}

pub fn countdown_size(countdown: &Countdown) -> Option<(f32, f32)> {
    let chars = (countdown.style.prefix.chars().count() + 6).max(5) as f32;
    let size = countdown.style.size.max(12.0);
    let h = (size * 1.35).ceil();
    let w = (chars * size * 0.62 + 24.0).ceil();
    Some((w, h))
}

/// Compose in scene order onto opaque black. Layout coordinates are output pixels.
/// The caller gates enabled canvases and supplies already orientation-correct frames.
/// Display/camera alpha is unused; window frames use premultiplied BGRA alpha.
/// Missing frames are skipped, never substituted or retained here. Inputs are immutable.
pub fn compose(
    scene: &Scene, canvas: Canvas, width: u32, height: u32,
    frames: &HashMap<u64, Arc<CapturedVideo>>,
) -> Result<CapturedVideo> {
    ensure!(width > 0 && height > 0 && width <= 3840 && height <= 2160, "Unsupported canvas dimensions");
    let stride = (width as usize).checked_mul(4).ok_or_else(|| anyhow::anyhow!("Canvas stride overflow"))?;
    let length = stride.checked_mul(height as usize)
        .filter(|&n| n <= isize::MAX as usize).ok_or_else(|| anyhow::anyhow!("Canvas allocation overflow"))?;
    // Validate all active inputs before allocating or drawing. No caller state changes.
    for source in &scene.sources {
        validate_source(source, canvas, frames)?;
    }
    let mut bgra = Vec::new();
    bgra.try_reserve_exact(length)?;
    bgra.resize(length, 0);
    for pixel in bgra.chunks_exact_mut(4) { pixel[3] = 255; }
    for source in &scene.sources {
        let layout = source.layout(canvas);
        if !layout.visible || layout.w < 1.0 || layout.h < 1.0 || source.opacity <= 0.001 { continue; }
        let opacity = source.opacity.clamp(0.0, 1.0) as f64;
        let native = frames.get(&source.id);
        let (rect, region) = match &source.kind {
            SourceKind::Color { .. } => ((layout.x, layout.y, layout.w, layout.h), [0.0, 0.0, 1.0, 1.0]),
            _ => {
                let Some(frame) = native else { continue };
                let size = (frame.width as f32, frame.height as f32);
                (contain((layout.x, layout.y, layout.w, layout.h), layout.crop.visible(size)).0, layout.crop.uv(size))
            }
        };
        let (x, y, w, h) = (rect.0 as f64, rect.1 as f64, rect.2 as f64, rect.3 as f64);
        let start_x = (x - 0.5).ceil().clamp(0.0, width as f64) as usize;
        let start_y = (y - 0.5).ceil().clamp(0.0, height as f64) as usize;
        let end_x = (x + w - 0.5).ceil().clamp(0.0, width as f64) as usize;
        let end_y = (y + h - 0.5).ceil().clamp(0.0, height as f64) as usize;
        for py in start_y..end_y {
            for px in start_x..end_x {
                let color = match &source.kind {
                    SourceKind::Color { rgb } => [(rgb & 255) as f64, ((rgb >> 8) & 255) as f64, ((rgb >> 16) & 255) as f64, 255.0],
                    _ => {
                        let frame = native.expect("Validated source frame");
                        let u = (px as f64 + 0.5 - x) / w;
                        let v = (py as f64 + 0.5 - y) / h;
                        filtered(frame, region, (u, v), (w, h), matches!(source.kind, SourceKind::Window { .. }))
                    }
                };
                let dst = &mut bgra[py * stride + px * 4..][..4];
                let alpha = color[3] / 255.0 * opacity;
                for channel in 0..3 {
                    dst[channel] = (color[channel] * opacity + dst[channel] as f64 * (1.0 - alpha)).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    Ok(CapturedVideo { width, height, stride, bgra })
}

fn validate_source(source: &Source, canvas: Canvas, frames: &HashMap<u64, Arc<CapturedVideo>>) -> Result<()> {
    let l = source.layout(canvas);
    if !l.visible { return Ok(()); }
    ensure!([l.x, l.y, l.w, l.h, l.x + l.w, l.y + l.h, source.opacity,
        l.crop.left, l.crop.top, l.crop.right, l.crop.bottom].iter().all(|v| v.is_finite()), "Non-finite source geometry or opacity");
    if l.w < 1.0 || l.h < 1.0 || source.opacity <= 0.001 { return Ok(()); }
    ensure!(matches!(source.kind, SourceKind::Color { .. } | SourceKind::Display { .. } | SourceKind::Window { .. } | SourceKind::Camera { .. }), "Unsupported CPU source kind: {}", source.kind.type_label());
    let fx = &source.effects;
    ensure!(fx.radius.is_finite() && fx.border_width.is_finite(), "Non-finite source effect");
    ensure!(!fx.remove_background && !fx.fast_cutout && fx.mask == Mask::None && fx.border_width == 0.0 && !fx.shadow, "CPU source effects are not implemented");
    if matches!(source.kind, SourceKind::Color { .. }) { return Ok(()); }
    let Some(frame) = frames.get(&source.id) else { return Ok(()); };
    ensure!(frame.width > 0 && frame.height > 0 && frame.width <= 16384 && frame.height <= 16384, "Invalid source frame dimensions");
    let row = (frame.width as usize).checked_mul(4).ok_or_else(|| anyhow::anyhow!("Frame row overflow"))?;
    ensure!(frame.stride >= row, "Frame stride is shorter than a row");
    let end = frame.stride.checked_mul(frame.height as usize - 1)
        .and_then(|n| n.checked_add(row)).filter(|&n| n <= isize::MAX as usize)
        .ok_or_else(|| anyhow::anyhow!("Frame buffer overflow"))?;
    ensure!(frame.bgra.len() >= end, "Source frame buffer is truncated");
    Ok(())
}

/// Area integration for minification preserves subpixel strokes even at >2x reduction.
/// Magnification interpolates adjacent texel centers; both paths clamp to crop edges.
fn filtered(frame: &CapturedVideo, uv: [f32; 4], pos: (f64, f64), size: (f64, f64), alpha: bool) -> [f64; 4] {
    let bounds = [uv[0] as f64 * frame.width as f64, uv[1] as f64 * frame.height as f64,
        uv[2] as f64 * frame.width as f64, uv[3] as f64 * frame.height as f64];
    let sx = axis(bounds[0], bounds[2], pos.0, size.0);
    let sy = axis(bounds[1], bounds[3], pos.1, size.1);
    let mut sum = [0.0; 4];
    let mut weight = 0.0;
    for iy in sy.start..sy.end {
        let wy = sy.weight(iy);
        for ix in sx.start..sx.end {
            let w = sx.weight(ix) * wy;
            let offset = iy * frame.stride + ix * 4;
            let p = &frame.bgra[offset..offset + 4];
            let a = if alpha { p[3] as f64 } else { 255.0 };
            for c in 0..3 { sum[c] += (p[c] as f64).min(a) * w; }
            sum[3] += a * w;
            weight += w;
        }
    }
    for c in &mut sum { *c /= weight; }
    sum
}

struct Axis { start: usize, end: usize, lo: f64, hi: f64, linear: bool }
impl Axis {
    fn weight(&self, pixel: usize) -> f64 {
        if self.linear { (1.0 - (pixel as f64 + 0.5 - self.lo).abs()).max(0.0) }
        else { (self.hi.min(pixel as f64 + 1.0) - self.lo.max(pixel as f64)).max(0.0) }
    }
}

fn axis(lo: f64, hi: f64, pos: f64, size: f64) -> Axis {
    // Crop helpers produce integer edges, modulo normalized UV round-off.
    let (lo, hi) = (lo.round(), hi.round());
    let span = (hi - lo) / size;
    let center = lo + pos * (hi - lo);
    if span > 1.0 {
        let a = (center - span * 0.5).max(lo);
        let b = (center + span * 0.5).min(hi);
        Axis { start: a.floor() as usize, end: b.ceil() as usize, lo: a, hi: b, linear: false }
    } else {
        let center = center.clamp(lo + 0.5, hi - 0.5);
        Axis { start: (center - 0.5).floor() as usize, end: ((center + 0.5).ceil() as usize).min(hi as usize), lo: center, hi, linear: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Crop, Layout, Mask, Source, SourceKind};

    fn solid(rgb: u32, size: (u32, u32)) -> Source {
        Source::new("Color", SourceKind::Color { rgb }, size)
    }

    fn scene(sources: Vec<Source>) -> Scene {
        Scene { sources, ..Scene::new("Fixture") }
    }

    fn frame(width: u32, height: u32, pixels: Vec<u8>) -> Arc<CapturedVideo> {
        Arc::new(CapturedVideo { width, height, stride: width as usize * 4, bgra: pixels })
    }

    fn pixel(frame: &CapturedVideo, x: usize, y: usize) -> [u8; 4] {
        frame.bgra[y * frame.stride + x * 4..][..4].try_into().unwrap()
    }

    fn screen(size: (u32, u32)) -> Source {
        Source::new("Screen", SourceKind::Display { display_id: 1, show_cursor: false, uuid: None }, size)
    }

    #[test]
    fn mac_order_solids_and_opacity_on_opaque_canvas() {
        let mut top = solid(0xff0000, (2, 2));
        top.opacity = 0.5;
        top.w = 1.0;
        let out = compose(&scene(vec![solid(0x0000ff, (2, 2)), top]), Canvas::Main, 2, 2, &HashMap::new()).unwrap();
        assert_eq!((out.width, out.height, out.stride, out.bgra.len()), (2, 2, 8, 16));
        assert_eq!(pixel(&out, 0, 0), [128, 0, 128, 255]);
        assert_eq!(pixel(&out, 1, 1), [255, 0, 0, 255]);
    }

    #[test]
    fn premultiplied_transparency_and_source_opacity() {
        let mut source = Source::new("Window", SourceKind::Window { window_id: 1, title: "Fixture".into() }, (1, 1));
        source.opacity = 0.5;
        let frames = HashMap::from([(source.id, frame(1, 1, vec![0, 0, 128, 128]))]);
        let out = compose(&scene(vec![solid(0x0000ff, (1, 1)), source]), Canvas::Main, 1, 1, &frames).unwrap();
        assert_eq!(pixel(&out, 0, 0), [191, 0, 64, 255]);
    }

    #[test]
    fn display_ignores_unused_native_alpha() {
        let source = screen((1, 1));
        let frames = HashMap::from([(source.id, frame(1, 1, vec![12, 34, 56, 0]))]);
        let out = compose(&scene(vec![source]), Canvas::Main, 1, 1, &frames).unwrap();
        assert_eq!(pixel(&out, 0, 0), [12, 34, 56, 255]);
    }

    #[test]
    fn crop_does_not_bleed_and_contain_preserves_aspect() {
        let mut source = screen((8, 8));
        source.crop = Crop { left: 8.0, ..Crop::default() };
        let pixels = (0..8).flat_map(|_| (0..16).flat_map(|x| if x < 8 { [0, 0, 255, 255] } else { [0, 255, 0, 255] })).collect();
        let frames = HashMap::from([(source.id, frame(16, 8, pixels))]);
        let out = compose(&scene(vec![source.clone()]), Canvas::Main, 8, 8, &frames).unwrap();
        assert!(out.bgra.chunks_exact(4).all(|p| p == [0, 255, 0, 255]));
        source.crop = Crop::default();
        let out = compose(&scene(vec![source]), Canvas::Main, 8, 8, &frames).unwrap();
        assert_eq!(pixel(&out, 0, 0), [0, 0, 0, 255]);
        assert_eq!(pixel(&out, 0, 2), [0, 0, 255, 255]);
        assert_eq!(pixel(&out, 7, 5), [0, 255, 0, 255]);
        assert_eq!(pixel(&out, 7, 7), [0, 0, 0, 255]);
    }

    #[test]
    fn filtering_keeps_thin_features_when_reducing_and_interpolates_enlargement() {
        let source = screen((1, 1));
        let pixels = (0..16).flat_map(|x| if x == 1 { [255, 255, 255, 255] } else { [0, 0, 0, 255] }).collect();
        let frames = HashMap::from([(source.id, frame(16, 1, pixels))]);
        let out = compose(&scene(vec![source.clone()]), Canvas::Main, 1, 1, &frames).unwrap();
        assert_eq!(pixel(&out, 0, 0), [16, 16, 16, 255]);
        let mut source = source;
        source.set_rect((0.0, 0.0, 4.0, 2.0));
        let frames = HashMap::from([(source.id, frame(2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]))]);
        let out = compose(&scene(vec![source]), Canvas::Main, 4, 2, &frames).unwrap();
        assert_eq!(pixel(&out, 1, 0), [64, 64, 64, 255]);
        assert_eq!(pixel(&out, 2, 0), [191, 191, 191, 255]);
    }

    #[test]
    fn visibility_and_missing_frames_leave_background_without_mutating_cache() {
        let mut hidden = solid(0xff0000, (2, 2));
        hidden.visible = false;
        let source = screen((2, 2));
        let frames = HashMap::new();
        let out = compose(&scene(vec![solid(0x112233, (2, 2)), hidden, source]), Canvas::Main, 2, 2, &frames).unwrap();
        assert_eq!(pixel(&out, 0, 0), [0x33, 0x22, 0x11, 255]);
        assert!(frames.is_empty());
    }

    #[test]
    fn vertical_layout_is_independent_and_honors_visibility() {
        let mut source = solid(0xff0000, (2, 2));
        source.vertical = Some(Layout { x: 1.0, y: 2.0, w: 1.0, h: 2.0, crop: Crop::default(), visible: true });
        let scene = scene(vec![source]);
        let main = compose(&scene, Canvas::Main, 2, 4, &HashMap::new()).unwrap();
        let vertical = compose(&scene, Canvas::Vertical, 2, 4, &HashMap::new()).unwrap();
        assert_eq!(pixel(&main, 0, 0), [0, 0, 255, 255]);
        assert_eq!(pixel(&vertical, 0, 0), [0, 0, 0, 255]);
        assert_eq!(pixel(&vertical, 1, 3), [0, 0, 255, 255]);
        let mut scene = scene;
        scene.sources[0].vertical.as_mut().unwrap().visible = false;
        let out = compose(&scene, Canvas::Vertical, 2, 4, &HashMap::new()).unwrap();
        assert!(out.bgra.chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
    }

    #[test]
    fn invalid_geometry_dimensions_buffers_and_unsupported_content_return_errors() {
        let mut source = screen((2, 2));
        let frames = HashMap::from([(source.id, frame(2, 2, vec![0; 15]))]);
        assert!(compose(&scene(vec![source.clone()]), Canvas::Main, 2, 2, &frames).is_err());
        for size in [(0, 2), (3841, 2), (2, 2161), (u32::MAX, u32::MAX)] {
            assert!(compose(&scene(vec![]), Canvas::Main, size.0, size.1, &HashMap::new()).is_err());
        }
        source.x = f32::NAN;
        assert!(compose(&scene(vec![source]), Canvas::Main, 2, 2, &HashMap::new()).is_err());
        let mut source = solid(0, (2, 2));
        source.effects.mask = Mask::Circle;
        assert!(compose(&scene(vec![source]), Canvas::Main, 2, 2, &HashMap::new()).is_err());
        let source = Source::new("Text", SourceKind::Text { text: "Hello".into(), size: 12.0, rgb: 0xffffff }, (2, 2));
        assert!(compose(&scene(vec![source]), Canvas::Main, 2, 2, &HashMap::new()).is_err());
    }

    #[test]
    fn padded_rows_and_offscreen_clipping_are_safe() {
        let mut source = screen((2, 2));
        source.x = -1.0;
        let video = Arc::new(CapturedVideo { width: 2, height: 2, stride: 12, bgra: vec![0, 0, 255, 255, 0, 255, 0, 255, 9, 9, 9, 9, 255, 0, 0, 255, 255, 255, 255, 255] });
        let frames = HashMap::from([(source.id, video)]);
        let out = compose(&scene(vec![source]), Canvas::Main, 2, 2, &frames).unwrap();
        assert_eq!(pixel(&out, 0, 0), [0, 255, 0, 255]);
        assert_eq!(pixel(&out, 0, 1), [255, 255, 255, 255]);
        assert_eq!(pixel(&out, 1, 0), [0, 0, 0, 255]);
    }
}
