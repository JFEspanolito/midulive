#![cfg(target_os = "windows")]
use std::{fs, process::Command};

fn run(args: &[&str], directory: &std::path::Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_midulive"))
        .args(args)
        .env("MIDULIVE_LOG_DIR", directory.join("logs"))
        .output()
        .unwrap()
}

#[test]
fn real_codecs_record_parseable_avc_aac_and_existing_files_are_preserved() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("recording.flv");
    let filename = path.to_str().unwrap();
    let output = run(
        &[
            "--windows-live",
            "--record",
            filename,
            "--source",
            "test",
            "--audio",
            "silence",
            "--seconds",
            "1",
            "--size",
            "320x180",
        ],
        temporary.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(status["video_frames"].as_u64().unwrap() >= 15);
    assert!(status["audio_packets"].as_u64().unwrap() >= 40);
    assert_eq!(status["running"], false);
    assert!(status["error"].is_null());
    let data = fs::read(&path).unwrap();
    assert_eq!(&data[..13], b"FLV\x01\x05\0\0\0\x09\0\0\0\0");
    let mut offset = 13usize;
    let (mut avc_header, mut aac_header, mut video, mut audio) = (false, false, 0, 0);
    let mut timestamps = [0u32; 2];
    while offset < data.len() {
        assert!(data.len() - offset >= 15);
        let kind = data[offset];
        let size =
            u32::from_be_bytes([0, data[offset + 1], data[offset + 2], data[offset + 3]]) as usize;
        let timestamp = u32::from_be_bytes([
            data[offset + 7],
            data[offset + 4],
            data[offset + 5],
            data[offset + 6],
        ]);
        let payload = &data[offset + 11..offset + 11 + size];
        assert_eq!(
            u32::from_be_bytes(
                data[offset + 11 + size..offset + 15 + size]
                    .try_into()
                    .unwrap()
            ) as usize,
            size + 11
        );
        match kind {
            9 => {
                assert_eq!(payload[0] & 15, 7);
                assert!(timestamp >= timestamps[0]);
                timestamps[0] = timestamp;
                if payload[1] == 0 {
                    assert_eq!(payload[5], 1);
                    avc_header = true;
                }
                if payload[1] == 1 {
                    assert!(avc_header);
                    video += 1;
                    let mut nal = 5;
                    while nal < payload.len() {
                        let len =
                            u32::from_be_bytes(payload[nal..nal + 4].try_into().unwrap()) as usize;
                        assert!(len > 0);
                        nal += 4 + len;
                    }
                    assert_eq!(nal, payload.len());
                }
            }
            8 => {
                assert_eq!(payload[0] >> 4, 10);
                assert!(timestamp >= timestamps[1]);
                timestamps[1] = timestamp;
                if payload[1] == 0 {
                    assert_eq!(&payload[2..], &[0x11, 0x90]);
                    aac_header = true;
                }
                if payload[1] == 1 {
                    assert!(aac_header);
                    assert!(payload.len() > 2);
                    audio += 1;
                }
            }
            18 => {}
            _ => panic!("Unexpected FLV tag"),
        }
        offset += 15 + size;
    }
    assert_eq!(video, status["video_frames"].as_u64().unwrap());
    assert_eq!(audio, status["audio_packets"].as_u64().unwrap());
    assert!(timestamps[0] >= 500 && timestamps[1] >= 500);
    let rejected = run(&["--windows-live", "--record", filename], temporary.path());
    assert!(!rejected.status.success());
    assert_eq!(
        fs::read(&path).unwrap(),
        data,
        "Rejected recording must not overwrite stored data"
    );
}

#[test]
fn invalid_live_arguments_fail_without_starting_preview_or_creating_output() {
    let temporary = tempfile::tempdir().unwrap();
    for args in [
        vec!["--windows-live"],
        vec!["--windows-live", "--audio", "unknown"],
        vec!["--windows-live", "--rtmp", "rtmp://127.0.0.1/live"],
        vec!["--windows-live", "--seconds", "0"],
    ] {
        let output = run(&args, temporary.path());
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Windows preview adapter"));
    }
}
