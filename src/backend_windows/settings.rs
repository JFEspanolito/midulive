//! Windows live-panel preferences. Credentials and output media are never stored here.
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::{io::Write as _, path::{Path, PathBuf}};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveSettings {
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
            Ok(data) => serde_json::from_slice(&data).context("Invalid Windows setting.json"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                defaults.save(path)?;
                Ok(defaults.clone())
            }
            Err(error) => Err(error).context("Cannot read Windows setting.json"),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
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
        };
        selected.save(&path).unwrap();
        assert_eq!(LiveSettings::load_or_create(&path, &defaults).unwrap(), selected);
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 4);
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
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
