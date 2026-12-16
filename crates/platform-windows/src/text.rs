//! DirectWrite + Direct2D + WIC offscreen text rasterizer for overlays, chat, and alerts.
use crate::CapturedVideo;
use std::{marker::PhantomData, rc::Rc};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, RPC_E_CHANGED_MODE},
        Graphics::{
            Direct2D::{
                Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT},
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                D2D1CreateFactory, ID2D1Factory,
            },
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Imaging::*,
        },
        System::Com::*,
    },
    core::{Error, HSTRING, Result, w},
};

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub font_family: String,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    /// RGBA 0..=1 color for text foreground.
    pub color: [f32; 4],
    /// Optional RGBA 0..=1 background fill.
    pub background: Option<[f32; 4]>,
    pub max_width: u32,
    pub max_height: u32,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font_family: "Segoe UI".to_string(),
            font_size: 24.0,
            bold: false,
            italic: false,
            color: [1.0, 1.0, 1.0, 1.0],
            background: None,
            max_width: 1280,
            max_height: 720,
        }
    }
}

struct TextRuntime {
    owns_com: bool,
    _thread: PhantomData<Rc<()>>,
}

impl TextRuntime {
    fn new() -> Result<Self> {
        // SAFETY: balanced COM initialization on the owning thread.
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status.is_err() && status != RPC_E_CHANGED_MODE {
            return Err(Error::from_hresult(status));
        }
        Ok(Self {
            owns_com: status.is_ok(),
            _thread: PhantomData,
        })
    }
}

impl Drop for TextRuntime {
    fn drop(&mut self) {
        if self.owns_com {
            // SAFETY: balanced with CoInitializeEx on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Thread-bound DirectWrite + Direct2D text rasterizer producing premultiplied BGRA8 frames.
pub struct TextRasterizer {
    dwrite: IDWriteFactory,
    d2d: ID2D1Factory,
    wic: IWICImagingFactory,
    _runtime: TextRuntime,
}

impl TextRasterizer {
    pub fn new() -> Result<Self> {
        let runtime = TextRuntime::new()?;
        // SAFETY: COM is initialized; create single-threaded DWrite, D2D1, and WIC factories.
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            Ok(Self {
                dwrite,
                d2d,
                wic,
                _runtime: runtime,
            })
        }
    }

    /// Rasterizes `text` using `style` into an owned premultiplied BGRA8 `CapturedVideo` sized to the layout.
    pub fn rasterize(&self, text: &str, style: &TextStyle) -> Result<CapturedVideo> {
        if style.max_width == 0 || style.max_height == 0 || style.font_size <= 0.0 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let family = if style.font_family.trim().is_empty() {
            HSTRING::from("Segoe UI")
        } else {
            HSTRING::from(style.font_family.as_str())
        };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let weight = if style.bold {
            DWRITE_FONT_WEIGHT_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let font_style = if style.italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };

        // SAFETY: valid DWrite/D2D1/WIC factories on the owning thread.
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                &family,
                None,
                weight,
                font_style,
                DWRITE_FONT_STRETCH_NORMAL,
                style.font_size,
                w!(""),
            )?;
            let layout = self.dwrite.CreateTextLayout(
                &utf16,
                &format,
                style.max_width as f32,
                style.max_height as f32,
            )?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;

            let width = (metrics.widthIncludingTrailingWhitespace.ceil() as u32)
                .clamp(1, style.max_width);
            let height = (metrics.height.ceil() as u32).clamp(1, style.max_height);

            let bitmap = self.wic.CreateBitmap(
                width,
                height,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )?;
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = self.d2d.CreateWicBitmapRenderTarget(&bitmap, &rt_props)?;
            let fg = D2D1_COLOR_F {
                r: style.color[0],
                g: style.color[1],
                b: style.color[2],
                a: style.color[3],
            };
            let brush = rt.CreateSolidColorBrush(&fg, None)?;

            rt.BeginDraw();
            let clear_color = style.background.map_or(
                D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                },
                |bg| D2D1_COLOR_F {
                    r: bg[0],
                    g: bg[1],
                    b: bg[2],
                    a: bg[3],
                },
            );
            rt.Clear(Some(&clear_color));
            rt.DrawTextLayout(
                Default::default(),
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            rt.EndDraw(None, None)?;

            let stride = width as usize * 4;
            let mut bgra = vec![0u8; stride * height as usize];
            bitmap.CopyPixels(std::ptr::null(), stride as u32, &mut bgra)?;
            Ok(CapturedVideo {
                width,
                height,
                stride,
                bgra,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_text_with_nonzero_alpha_pixels() {
        let rasterizer = TextRasterizer::new().unwrap();
        let frame = rasterizer
            .rasterize("Midulive Live 123", &TextStyle::default())
            .unwrap();
        assert!(frame.width > 10 && frame.height > 10);
        assert_eq!(frame.bgra.len(), frame.stride * frame.height as usize);
        assert!(
            frame.bgra.chunks_exact(4).any(|px| px[3] > 0),
            "rasterized text must contain visible glyph alpha"
        );
    }

    #[test]
    fn rejects_zero_dimensions_or_font_size() {
        let rasterizer = TextRasterizer::new().unwrap();
        let mut style = TextStyle::default();
        style.font_size = 0.0;
        assert!(rasterizer.rasterize("hello", &style).is_err());
        style.font_size = 16.0;
        style.max_width = 0;
        assert!(rasterizer.rasterize("hello", &style).is_err());
    }
}
