//! Windows live-panel preferences. Credentials and output media are never stored here.
#![allow(dead_code)]
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::{io::Write as _, path::{Path, PathBuf}};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveSettings {
    pub audio_controls: crate::windows_engine::audio::AudioControls,
    pub language: crate::i18n::Language,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub display_device: Option<String>,
    pub recording_path: String,
}

pub fn path() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())
        .context("Windows local application data directory is unavailable")?;
    Ok(PathBuf::from(base).join("midulive").join("setting.json"))
}

impl LiveSettings {
    pub fn load_or_create(path: &Path, defaults: &Self) -> Result<Self> {
        match std::fs::read(path) {
            Ok(data) => {
                let settings: Self = serde_json::from_slice(&data).context("Invalid Windows setting.json")?;
                settings.audio_controls.validate()?;
                Ok(settings)
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                defaults.save(path)?;
                Ok(defaults.clone())
            }
            Err(error) => Err(error).context("Cannot read Windows setting.json"),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.audio_controls.validate()?;
        let parent = path.parent().context("Settings path has no parent directory")?;
        std::fs::create_dir_all(parent)?;
        let data = serde_json::to_vec_pretty(self)?;
        // A same-directory temporary file prevents partial JSON from replacing saved settings.
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        temporary.write_all(&data)?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_settings_and_restores_only_requested_fields() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("app/setting.json");
        let defaults = LiveSettings {
            display_device: Some("DISPLAY1".into()),
            output_device: Some("default-output".into()),
            ..Default::default()
        };
        assert_eq!(LiveSettings::load_or_create(&path, &defaults).unwrap(), defaults);
        let selected = LiveSettings {
            input_device: Some("microphone-2".into()),
            output_device: None,
            display_device: Some("DISPLAY3".into()),
            recording_path: "E:\\Vídeos\\capture.flv".into(),
            language: crate::i18n::Language::English,
            audio_controls: crate::windows_engine::audio::AudioControls::default(),
        };
        let mut selected = selected;
        selected.audio_controls.sources[0].gain = 0.45;
        selected.audio_controls.sources[1].muted = true;
        selected.save(&path).unwrap();
        assert_eq!(LiveSettings::load_or_create(&path, &defaults).unwrap(), selected);
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 6);
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn legacy_settings_default_to_system_language_without_changing_preferences() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("setting.json");
        let legacy = br#"{"input_device":"mic","output_device":null,"display_device":"DISPLAY3","recording_path":"capture.flv"}"#;
        std::fs::write(&path, legacy).unwrap();
        let saved = LiveSettings::load_or_create(&path, &LiveSettings::default()).unwrap();
        assert_eq!(saved.audio_controls, crate::windows_engine::audio::AudioControls::default());
        assert_eq!(saved.language, crate::i18n::Language::System);
        assert_eq!(saved.input_device.as_deref(), Some("mic"));
        assert_eq!(saved.output_device, None);
        assert_eq!(saved.display_device.as_deref(), Some("DISPLAY3"));
        assert_eq!(saved.recording_path, "capture.flv");
        assert_eq!(std::fs::read(&path).unwrap(), legacy);
        let mut five_fields: serde_json::Value = serde_json::from_slice(legacy).unwrap();
        five_fields["language"] = serde_json::to_value(crate::i18n::Language::English).unwrap();
        let bytes = serde_json::to_vec(&five_fields).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let saved = LiveSettings::load_or_create(&path, &LiveSettings::default()).unwrap();
        assert_eq!(saved.audio_controls, crate::windows_engine::audio::AudioControls::default());
        assert_eq!(saved.language, crate::i18n::Language::English);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn restores_every_supported_language() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("setting.json");
        for language in crate::i18n::Language::ALL {
            let settings = LiveSettings { language, ..Default::default() };
            settings.save(&path).unwrap();
            assert_eq!(LiveSettings::load_or_create(&path, &LiveSettings::default()).unwrap(), settings);
        }
    }

    #[test]
    fn invalid_audio_gain_never_replaces_existing_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("setting.json");
        let mut settings = LiveSettings::default();
        settings.save(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        settings.audio_controls.sources[0].gain = 2.01;
        assert!(settings.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let invalid = br#"{"audio_controls":{"sources":[{"gain":-1.0,"muted":false},{"gain":1.0,"muted":false}]}}"#;
        std::fs::write(&path, invalid).unwrap();
        assert!(LiveSettings::load_or_create(&path, &LiveSettings::default()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), invalid);
    }

    #[test]
    fn invalid_settings_are_preserved_instead_of_overwritten() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("setting.json");
        std::fs::write(&path, b"invalid json").unwrap();
        assert!(LiveSettings::load_or_create(&path, &LiveSettings::default()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"invalid json");
    }
}
