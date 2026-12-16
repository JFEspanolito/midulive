//! Windows Twitch alert overlay rasterizer backed by DirectWrite (`TextRasterizer`).
#![allow(dead_code)]
use anyhow::Result;
use platform_windows::{CapturedVideo, TextRasterizer, TextStyle};

pub struct AlertRenderer {
    rasterizer: TextRasterizer,
    style: TextStyle,
}

impl AlertRenderer {
    pub fn new(max_width: u32, max_height: u32) -> Result<Self> {
        let rasterizer = TextRasterizer::new()?;
        let style = TextStyle {
            font_family: "Segoe UI".to_string(),
            font_size: 26.0,
            bold: true,
            italic: false,
            color: [1.0, 0.96, 0.85, 1.0],
            background: Some([0.38, 0.22, 0.72, 0.88]),
            max_width,
            max_height,
        };
        Ok(Self { rasterizer, style })
    }

    pub fn render_alert(&self, title: &str, subtitle: Option<&str>) -> Result<CapturedVideo> {
        let text = match subtitle {
            Some(sub) if !sub.trim().is_empty() => format!("{title}\n{sub}"),
            _ => title.to_string(),
        };
        Ok(self.rasterizer.rasterize(&text, &self.style)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_twitch_alert_via_directwrite() {
        let renderer = AlertRenderer::new(640, 200).unwrap();
        let frame = renderer
            .render_alert("Nuevo suscriptor", Some("Gracias por apoyar!"))
            .unwrap();
        assert!(frame.width > 0 && frame.height > 0);
        assert!(frame.bgra.chunks_exact(4).any(|px| px[3] > 0));
    }
}
