//! Exercise build settings independently of platform-specific application dependencies.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

static FIXTURE: OnceLock<PathBuf> = OnceLock::new();

fn fixture() -> &'static Path {
    FIXTURE.get_or_init(|| {
        let directory =
            std::env::temp_dir().join(format!("midulive-build-probe-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let result = Command::new("rustc")
            .args(["--edition=2024", "build/settings.rs", "-o"])
            .arg(directory.join("build-probe.exe"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        directory
    })
}

fn run(target: &str, directory: &Path) -> Output {
    Command::new(fixture().join("build-probe.exe"))
        .env("CARGO_MANIFEST_DIR", directory)
        .env("CARGO_CFG_TARGET_OS", target)
        .env_remove("MIDULIVE_TWITCH_CLIENT_ID")
        .env_remove("MIDULIVE_YOUTUBE_CLIENT_ID")
        .env_remove("MIDULIVE_YOUTUBE_CLIENT_SECRET")
        .output()
        .unwrap()
}

#[test]
fn windows_does_not_link_an_apple_plist() {
    let result = run("windows", fixture());
    assert!(result.status.success());
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(!output.contains("rustc-link-arg"), "{output}");
    assert!(!output.contains("Info.plist"), "{output}");
    assert!(output.contains("cargo:rerun-if-env-changed=MIDULIVE_TWITCH_CLIENT_ID"));
}

#[test]
fn macos_keeps_the_original_plist_link_action() {
    let result = run("macos", fixture());
    assert!(result.status.success());
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(output.contains("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,"));
    assert!(output.contains("resources/Info.plist") || output.contains("resources\\Info.plist"));
}

#[test]
fn credentials_keep_environment_precedence_on_both_targets() {
    let directory = fixture().join("credentials");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join(".env.local"), "# fixture\nMIDULIVE_TWITCH_CLIENT_ID=file-value\nMIDULIVE_YOUTUBE_CLIENT_ID=\"youtube-value\"\nUNRELATED_SETTING=ignored\n").unwrap();
    for target in ["windows", "macos"] {
        let output = Command::new(fixture().join("build-probe.exe"))
            .env("CARGO_MANIFEST_DIR", &directory)
            .env("CARGO_CFG_TARGET_OS", target)
            .env("MIDULIVE_TWITCH_CLIENT_ID", "environment-value")
            .env_remove("MIDULIVE_YOUTUBE_CLIENT_ID")
            .env_remove("MIDULIVE_YOUTUBE_CLIENT_SECRET")
            .output()
            .unwrap();
        assert!(output.status.success());
        let output = String::from_utf8(output.stdout).unwrap();
        assert!(!output.contains("rustc-env=MIDULIVE_TWITCH_CLIENT_ID="));
        assert!(output.contains("cargo:rustc-env=MIDULIVE_YOUTUBE_CLIENT_ID=youtube-value"));
        assert!(!output.contains("UNRELATED_SETTING"));
    }
}

#[cfg(windows)]
#[test]
fn windows_executable_contains_the_gpui_taskbar_icon() {
    use object::read::pe::{PeFile64, ResourceDirectory};
    use object::{Object, ObjectSection};

    let exe = std::fs::read(env!("CARGO_BIN_EXE_midulive")).unwrap();
    let pe = PeFile64::parse(&*exe).unwrap();
    let section = pe
        .section_by_name(".rsrc")
        .expect("missing Windows resources");
    let resources = ResourceDirectory::new(section.data().unwrap());
    let types = resources.root().unwrap();
    let entries = |kind| {
        types
            .entries
            .iter()
            .find(|entry| entry.name_or_id().id() == Some(kind))
            .unwrap_or_else(|| panic!("missing resource type {kind}"))
            .data(resources)
            .unwrap()
            .table()
            .unwrap()
    };
    // GPUI calls LoadImageW with integer ID 1 (RT_GROUP_ICON).
    let groups = entries(14);
    assert!(
        groups
            .entries
            .iter()
            .any(|entry| entry.name_or_id().id() == Some(1))
    );
    assert!(!entries(3).entries.is_empty(), "missing RT_ICON images");
}
