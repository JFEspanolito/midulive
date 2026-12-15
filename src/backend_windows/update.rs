//! Windows release version parsing, asset selection, and SHA-256 verification.
use sha2::{Digest, Sha256};
use std::cmp::Ordering;

pub const REPO: &str = "midudev/midulive";
pub const PORTABLE_SUFFIX: &str = "-windows-x86_64-portable.zip";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub numbers: [u64; 3],
    pub pre: Option<String>,
}

impl Version {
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
