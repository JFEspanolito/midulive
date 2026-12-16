//! Dimensions are logical GPUI pixels, including at non-default display scales.
#![allow(dead_code)]
const MIN_WIDTHS: [f32; 5] = [160., 202., 242., 368., 216.];

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub width: f32,
    pub widths: [f32; 5],
    pub dock: f32,
    pub compact: bool,
    pub gap: f32,
}

impl Layout {
    pub fn new(width: f32, height: f32) -> Self {
        let minimum = MIN_WIDTHS.iter().sum::<f32>();
        let compact = width < minimum;
        let widths = if compact {
            [width; 5]
        } else {
            MIN_WIDTHS.map(|min| min * width / minimum)
        };
        let dock = (height * 0.36)
            .clamp(268., 440.)
            .min((height - 256.).max(160.));
        let gap = (width / 150.).clamp(6., 18.);
        Self {
            width,
            widths,
            dock,
            compact,
            gap,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_width_fits_without_horizontal_dock_scroll() {
        for width in 720..=3840 {
            let layout = Layout::new(width as f32, 900.);
            let used = if layout.compact { layout.widths[0] } else { layout.widths.iter().sum() };
            assert!((used - width as f32).abs() < 0.01);
            for (panel, minimum) in layout.widths.iter().zip(MIN_WIDTHS) {
                assert!(*panel >= minimum);
            }
        }
    }

    #[test]
    fn dock_uses_every_pixel_and_each_panel_grows() {
        let regular = Layout::new(1366., 768.);
        let large = Layout::new(1920., 1080.);
        for layout in [regular, large] {
            assert!(!layout.compact);
            assert!((layout.widths.iter().sum::<f32>() - layout.width).abs() < 0.01);
            assert!(
                layout
                    .widths
                    .iter()
                    .zip(MIN_WIDTHS)
                    .all(|(w, min)| *w >= min)
            );
        }
        assert!(
            large
                .widths
                .iter()
                .zip(regular.widths)
                .all(|(w, prev)| *w > prev)
        );
        assert!(large.gap > regular.gap);
        assert!(large.dock > regular.dock);
    }

    #[test]
    fn small_windows_keep_every_tab_accessible_and_space_for_preview() {
        for width in [720., 960., 1150.] {
            let layout = Layout::new(width, 540.);
            assert!(layout.compact);
            assert_eq!(layout.widths, [width; 5]);
            assert!(540. - layout.dock - 40. - 48. - 28. >= 140.);
        }
    }
}
