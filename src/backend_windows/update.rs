//! Windows release version parsing, asset selection, and SHA-256 verification.
use crate::i18n::tr;
use crate::twitch::http;
use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

pub const REPO: &str = "midudev/midulive";
pub const PORTABLE_SUFFIX: &str = "-windows-x86_64-portable.zip";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub numbers: [u64; 3],
    pub pre: Option<String>,
}

impl Version {
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self {
            numbers: [0, 4, 0],
            pre: None,
        })
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches('v');
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_string())),
            Some(_) => return None,
            None => (text, None),
        };
        let mut parts = core.split('.').map(|n| n.parse::<u64>().ok());
        let numbers = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Self { numbers, pre })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.numbers[0], self.numbers[1], self.numbers[2])?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.numbers.cmp(&other.numbers).then_with(|| match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => a.cmp(b),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub notes: String,
    pub page: String,
    zip_url: String,
    sha256_url: String,
}

impl Release {
    #[cfg(test)]
    pub fn sample(version: &str, notes: &str) -> Self {
        Self {
            version: Version::parse(version).expect("version"),
            notes: notes.into(),
            page: format!("https://github.com/{REPO}/releases/tag/v{version}"),
            zip_url: String::new(),
            sha256_url: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    pub version: Version,
    pub page: String,
    pub date: Option<String>,
    pub sections: Vec<(String, Vec<String>)>,
}

#[derive(serde::Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(serde::Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

pub fn check(current: &Version) -> Result<Option<Release>> {
    if cfg!(test) {
        return Ok(None);
    }
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let resp = http::request("GET", &url, &[("X-GitHub-Api-Version", "2022-11-28")], http::Body::None)
        .context(tr("No se pudo consultar la última versión", "Could not look up the latest version"))?;
    if !resp.ok() {
        bail!("{}", trf!("GitHub respondió {}: {}", "GitHub answered {}: {}", resp.status, resp.error_message()));
    }
    let release: GitHubRelease = resp.json()?;
    let version = Version::parse(&release.tag_name)
        .ok_or_else(|| anyhow!(trf!("Versión no válida: {}", "Invalid version: {}", release.tag_name)))?;
    if release.draft || release.prerelease || version <= *current {
        return Ok(None);
    }
    let zip_name = format!("midulive-{version}{PORTABLE_SUFFIX}");
    let asset = |name: &str| release.assets.iter().find(|a| a.name == name).map(|a| a.browser_download_url.clone());
    Ok(Some(Release {
        zip_url: asset(&zip_name).unwrap_or_default(),
        sha256_url: asset(&format!("{zip_name}.sha256")).unwrap_or_default(),
        notes: release.body.unwrap_or_default().trim().to_string(),
        page: release.html_url,
        version,
    }))
}

pub fn changes_between(from: &Version, to: &Version) -> Result<Vec<Changes>> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=100");
    let resp = http::request("GET", &url, &[("X-GitHub-Api-Version", "2022-11-28")], http::Body::None)
        .context(tr("No se pudieron leer las novedades", "Could not read what's new"))?;
    if !resp.ok() {
        bail!("{}", trf!("GitHub respondió {}: {}", "GitHub answered {}: {}", resp.status, resp.error_message()));
    }
    let releases: Vec<GitHubRelease> = resp.json()?;
    let mut list = Vec::new();
    for r in releases {
        if r.draft || r.prerelease {
            continue;
        }
        let Some(v) = Version::parse(&r.tag_name) else {
            continue;
        };
        if v <= *from || v > *to {
            continue;
        }
        list.push(Changes {
            version: v,
            page: r.html_url,
            date: r.published_at.and_then(|s| s.get(..10).map(str::to_string)),
            sections: note_sections(r.body.as_deref().unwrap_or("")),
        });
    }
    list.sort_by(|a, b| b.version.cmp(&a.version));
    Ok(list)
}

pub fn note_sections(notes: &str) -> Vec<(String, Vec<String>)> {
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    for line in notes.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ").or_else(|| trimmed.strip_prefix("### ")) {
            sections.push((heading.trim().to_string(), Vec::new()));
        } else if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            if sections.is_empty() {
                sections.push((String::new(), Vec::new()));
            }
            if let Some(last) = sections.last_mut() {
                last.1.push(item.trim().to_string());
            }
        }
    }
    sections
}

pub fn running_app() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

pub fn install_blocker(_app: Option<&Path>) -> Option<&'static str> {
    Some(tr(
        "Las actualizaciones automáticas en Windows estarán disponibles cuando se publique el instalador firmado.",
        "Automatic updates on Windows will be enabled once the signed installer is published.",
    ))
}

pub fn take_failure() -> Option<String> {
    None
}

pub fn clean_leftovers(_app: &Path) {}

pub fn prepare(_release: &Release, _app: &Path, _progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<PathBuf> {
    bail!(
        "{}",
        tr(
            "Descarga la nueva versión desde GitHub.",
            "Download the new version from GitHub."
        )
    )
}

pub fn install_when_closed(_new_app: &Path, _app: &Path) -> Result<()> {
    bail!(
        "{}",
        tr(
            "Instalación automática aún no disponible en Windows.",
            "Automatic installation is not yet available on Windows."
        )
    )
}

#[allow(dead_code)]
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> bool {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 {
        return false;
    }
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    actual == expected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_orders_semver_versions() {
        let beta = Version::parse("v0.5.0-beta.1").unwrap();
        let release = Version::parse("0.5.0").unwrap();
        let older = Version::parse("0.4.0").unwrap();
        assert!(older < beta);
        assert!(beta < release);
        assert!(Version::parse("1.2").is_none());
        assert!(Version::parse("1.2.3-").is_none());
    }

    #[test]
    fn verifies_sha256_digest() {
        let expected = "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";
        assert!(verify_sha256(b"hello world", expected));
        assert!(!verify_sha256(b"hello world!", expected));
        assert!(!verify_sha256(b"hello world", "short"));
    }
}
