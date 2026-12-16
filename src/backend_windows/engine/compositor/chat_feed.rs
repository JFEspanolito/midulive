//! Windows chat feed overlay rasterizer backed by DirectWrite (`TextRasterizer`).
#![allow(dead_code)]
use anyhow::Result;
use platform_windows::{CapturedVideo, TextRasterizer, TextStyle};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatLine {
    pub author: String,
    pub message: String,
}

pub struct ChatFeedRenderer {
    rasterizer: TextRasterizer,
    style: TextStyle,
}

impl ChatFeedRenderer {
    pub fn new(max_width: u32, max_height: u32, font_size: f32) -> Result<Self> {
        let rasterizer = TextRasterizer::new()?;
        let style = TextStyle {
            font_family: "Segoe UI".to_string(),
            font_size,
            bold: false,
            italic: false,
            color: [1.0, 1.0, 1.0, 1.0],
            background: Some([0.05, 0.06, 0.09, 0.72]),
            max_width,
            max_height,
        };
        Ok(Self { rasterizer, style })
    }

    pub fn render_lines(&self, lines: &[ChatLine]) -> Result<Option<CapturedVideo>> {
        if lines.is_empty() {
            return Ok(None);
        }
        let body = lines
            .iter()
            .map(|l| format!("{}: {}", l.author, l.message))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(Some(self.rasterizer.rasterize(&body, &self.style)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_chat_lines_via_directwrite() {
        let renderer = ChatFeedRenderer::new(400, 300, 18.0).unwrap();
        assert!(renderer.render_lines(&[]).unwrap().is_none());
        let frame = renderer
            .render_lines(&[
                ChatLine {
                    author: "midudev".into(),
                    message: "Hola chat!".into(),
                },
                ChatLine {
                    author: "viewer".into(),
                    message: "Probando Windows".into(),
                },
            ])
            .unwrap()
            .unwrap();
        assert!(frame.width > 0 && frame.height > 0);
        assert!(frame.bgra.chunks_exact(4).any(|px| px[3] > 0));
    }
}
