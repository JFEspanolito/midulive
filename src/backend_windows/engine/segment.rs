//! Background segmentation and temporal mask smoothing for Windows camera sources.
#![allow(dead_code)]
use platform_windows::CapturedVideo;

/// Temporal alpha-matte smoother that stabilizes static regions across frames.
#[derive(Default)]
pub struct Matte {
    width: u32,
    height: u32,
    prev_luma: Vec<u8>,
    prev_alpha: Vec<u8>,
}

impl Matte {
    /// Smooths `alpha` (one byte per pixel) using motion between `bgra` and the previous frame.
    pub fn smooth(&mut self, bgra: &[u8], width: u32, height: u32, alpha: &mut [u8]) {
        let count = width as usize * height as usize;
        if count == 0 || alpha.len() != count || bgra.len() < count * 4 {
            return;
        }
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.prev_luma = vec![0; count];
            self.prev_alpha = alpha.to_vec();
            for (i, px) in bgra.chunks_exact(4).take(count).enumerate() {
                self.prev_luma[i] = luma(px[2], px[1], px[0]);
            }
            return;
        }

        for i in 0..count {
            let px = &bgra[i * 4..i * 4 + 4];
            let cur_luma = luma(px[2], px[1], px[0]);
            let diff = cur_luma.abs_diff(self.prev_luma[i]);
            self.prev_luma[i] = cur_luma;

            // Static pixels blend strongly with previous alpha; moving pixels update immediately.
            let prev_a = self.prev_alpha[i] as u16;
            let cur_a = alpha[i] as u16;
            let smoothed = if diff < 10 {
                (prev_a * 3 + cur_a) / 4
            } else if diff < 24 {
                (prev_a + cur_a) / 2
            } else {
                cur_a
            } as u8;
            alpha[i] = smoothed;
            self.prev_alpha[i] = smoothed;
        }
    }
}

#[inline]
fn luma(r: u8, g: u8, b: u8) -> u8 {
    ((u16::from(r) * 77 + u16::from(g) * 150 + u16::from(b) * 29) >> 8) as u8
}

/// Applies a single-channel alpha matte (0..=255) to `frame`, producing premultiplied BGRA8.
pub fn apply_matte_bgra(frame: &CapturedVideo, alpha: &[u8]) -> CapturedVideo {
    let count = frame.width as usize * frame.height as usize;
    let mut out = vec![0u8; count * 4];
    for i in 0..count {
        let a = alpha.get(i).copied().unwrap_or(255) as u16;
        let src_off = (i / frame.width as usize) * frame.stride + (i % frame.width as usize) * 4;
        if src_off + 4 <= frame.bgra.len() {
            let dst = &mut out[i * 4..i * 4 + 4];
            dst[0] = ((frame.bgra[src_off] as u16 * a) / 255) as u8;
            dst[1] = ((frame.bgra[src_off + 1] as u16 * a) / 255) as u8;
            dst[2] = ((frame.bgra[src_off + 2] as u16 * a) / 255) as u8;
            dst[3] = a as u8;
        }
    }
    CapturedVideo {
        width: frame.width,
        height: frame.height,
        stride: frame.width as usize * 4,
        bgra: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matte_smooths_static_pixels_and_applies_premultiplied_alpha() {
        let mut matte = Matte::default();
        let bgra = vec![200u8, 100, 50, 255, 200, 100, 50, 255];
        let mut a1 = vec![255, 0];
        matte.smooth(&bgra, 2, 1, &mut a1);
        assert_eq!(a1, [255, 0]);

        let mut a2 = vec![155, 100];
        matte.smooth(&bgra, 2, 1, &mut a2);
        // Static: (255*3 + 155)/4 = 230, (0*3 + 100)/4 = 25
        assert_eq!(a2, [230, 25]);

        let frame = CapturedVideo {
            width: 2,
            height: 1,
            stride: 8,
            bgra,
        };
        let masked = apply_matte_bgra(&frame, &a2);
        assert_eq!(masked.bgra[3], 230);
        assert_eq!(masked.bgra[7], 25);
    }
}
