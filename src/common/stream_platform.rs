//! Streaming presets shared by the native editors.
use crate::i18n::tr;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum Platform {
    YouTube,
    Twitch,
    Kick,
    Instagram,
    TikTok,
    X,
    Facebook,
    Custom,
}

impl Platform {
    pub const ALL: [Platform; 8] = [
        Platform::YouTube,
        Platform::Twitch,
        Platform::Kick,
        Platform::Instagram,
        Platform::TikTok,
        Platform::X,
        Platform::Facebook,
        Platform::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Platform::YouTube => "YouTube",
            Platform::Twitch => "Twitch",
            Platform::Kick => "Kick",
            Platform::Instagram => "Instagram",
            Platform::TikTok => "TikTok",
            Platform::X => "X",
            Platform::Facebook => "Facebook",
            Platform::Custom => tr("RTMP personalizado", "Custom RTMP"),
        }
    }

    /// Servidor de ingesta por defecto. Vacío = el usuario debe pegarlo.
    pub fn default_server(self) -> &'static str {
        match self {
            Platform::YouTube => "rtmps://a.rtmps.youtube.com:443/live2",
            Platform::Twitch => "rtmps://live.twitch.tv:443/app",
            Platform::Kick => "rtmps://fa723fc1b171.global-contribute.live-video.net:443/app",
            Platform::Instagram => "rtmps://live-upload.instagram.com:443/rtmp",
            Platform::TikTok => "",
            Platform::X => "rtmps://va.pscp.tv:443/x",
            // Sólo acepta RTMPS: por RTMP sin cifrar rechaza la conexión.
            Platform::Facebook => "rtmps://live-api-s.facebook.com:443/rtmp",
            Platform::Custom => "",
        }
    }
}
