#![cfg(target_os = "windows")]

use std::process::{Command, Output};

fn run(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_midulive"))
        .args(arguments)
        .env(
            "MIDULIVE_LOG_DIR",
            std::env::temp_dir().join(format!("midulive-cli-tests-{}", std::process::id())),
        )
        .output()
        .unwrap()
}

#[test]
fn help_describes_the_preview_without_starting_a_gpu_window() {
    let output = run(&["--help"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("--windows-preview-smoke"));
    assert!(stdout.contains("--windows-preview-benchmark"));
    assert!(stdout.contains("--windows-live"));
    assert!(stdout.contains("MIDULIVE_STREAM_KEY"));
}

#[test]
fn malformed_benchmarks_fail_before_creating_a_window() {
    for arguments in [
        vec!["--windows-preview-benchmark", "--seconds", "0"],
        vec!["--windows-preview-benchmark", "--seconds"],
        vec!["--windows-preview-benchmark", "--size", "9000x9000"],
        vec![
            "--windows-preview-benchmark",
            "--seconds",
            "1",
            "--seconds",
            "2",
        ],
        vec!["--windows-preview-benchmark", "--unknown"],
    ] {
        let output = run(&arguments);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("Invalid benchmark arguments:"), "{stderr}");
        assert!(!stderr.contains("Windows preview adapter:"));
    }
}

#[test]
fn unfinished_commands_fail_instead_of_being_silently_ignored() {
    for arguments in [["--selftest"], ["--import-obs"], ["--unknown-option"]] {
        let output = run(&arguments);
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("Use --help for supported arguments."),
            "{stderr}"
        );
    }
}
