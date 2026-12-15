#![cfg(target_os = "windows")]
//! Public CLI regressions: untrusted server messages must not persist stream keys.
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    thread,
    time::{Duration, Instant},
};
const SECRET: &str = "local-regression-stream-secret";
fn string(value: &str) -> Vec<u8> {
    let mut out = vec![2];
    out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    out.extend_from_slice(value.as_bytes());
    out
}
fn number(value: f64) -> Vec<u8> {
    let mut out = vec![0];
    out.extend_from_slice(&value.to_be_bytes());
    out
}
fn object(values: &[(&str, &str)]) -> Vec<u8> {
    let mut out = vec![3];
    for (key, value) in values {
        out.extend_from_slice(&(key.len() as u16).to_be_bytes());
        out.extend_from_slice(key.as_bytes());
        out.extend(string(value));
    }
    out.extend([0, 0, 9]);
    out
}
fn reply(
    socket: &mut TcpStream,
    sid: u32,
    name: &str,
    transaction: f64,
    value: Vec<u8>,
) -> io::Result<()> {
    let mut body = string(name);
    body.extend(number(transaction));
    body.push(5);
    body.extend(value);
    let mut header = vec![3, 0, 0, 0];
    header.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    header.push(20);
    header.extend_from_slice(&sid.to_le_bytes());
    socket.write_all(&header)?;
    for (i, chunk) in body.chunks(128).enumerate() {
        if i > 0 {
            socket.write_all(&[0xc3])?;
        }
        socket.write_all(chunk)?;
    }
    Ok(())
}
struct Partial {
    kind: u8,
    length: usize,
    data: Vec<u8>,
}
fn message(
    socket: &mut TcpStream,
    channels: &mut HashMap<u8, Partial>,
    chunk: &mut usize,
) -> io::Result<(u8, Vec<u8>)> {
    loop {
        let mut byte = [0];
        socket.read_exact(&mut byte)?;
        let format = byte[0] >> 6;
        let id = byte[0] & 63;
        if format == 0 {
            let mut header = [0u8; 11];
            socket.read_exact(&mut header)?;
            let length = u32::from_be_bytes([0, header[3], header[4], header[5]]) as usize;
            assert!(length <= 0xff_ffff);
            if header[..3] == [0xff, 0xff, 0xff] {
                let mut timestamp = [0; 4];
                socket.read_exact(&mut timestamp)?;
            }
            channels.insert(
                id,
                Partial {
                    kind: header[6],
                    length,
                    data: Vec::with_capacity(length),
                },
            );
        } else {
            assert_eq!(
                format, 3,
                "The current client emits type-0 and continuation headers"
            );
        }
        let part = channels.get_mut(&id).unwrap();
        let count = (*chunk).min(part.length - part.data.len());
        let start = part.data.len();
        part.data.resize(start + count, 0);
        socket.read_exact(&mut part.data[start..])?;
        if part.data.len() == part.length {
            let part = channels.remove(&id).unwrap();
            if part.kind == 1 {
                *chunk = u32::from_be_bytes(part.data[..4].try_into().unwrap()) as usize;
                assert!(*chunk > 0 && *chunk <= 65536);
            }
            return Ok((part.kind, part.data));
        }
    }
}
fn serve(listener: TcpListener, fatal: bool) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5))
            }
            Err(error) => return Err(error),
        }
    };
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut initial = [0u8; 1537];
    socket.read_exact(&mut initial)?;
    let mut handshake = vec![0; 3073];
    handshake[0] = 3;
    handshake[1537..].copy_from_slice(&initial[1..]);
    socket.write_all(&handshake)?;
    socket.read_exact(&mut initial[..1536])?;
    let mut channels = HashMap::new();
    let mut chunk = 128;
    loop {
        let (kind, data) = match message(&mut socket, &mut channels, &mut chunk) {
            Ok(message) => message,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                ) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if kind != 20 {
            continue;
        }
        assert_eq!(data[0], 2);
        let length = u16::from_be_bytes(data[1..3].try_into().unwrap()) as usize;
        let name = std::str::from_utf8(&data[3..3 + length]).unwrap();
        assert_eq!(data[3 + length], 0);
        let transaction = f64::from_be_bytes(data[4 + length..12 + length].try_into().unwrap());
        match name {
            "connect" => reply(
                &mut socket,
                0,
                "_result",
                transaction,
                object(&[("code", "NetConnection.Connect.Success")]),
            )?,
            "releaseStream" => reply(
                &mut socket,
                0,
                "_error",
                transaction,
                object(&[
                    ("level", "error"),
                    ("code", "Legacy.Unsupported"),
                    ("description", &format!("Unknown stream {SECRET}")),
                ]),
            )?,
            "createStream" => reply(&mut socket, 0, "_result", transaction, number(1.0))?,
            "publish" => {
                let fields = if fatal {
                    object(&[
                        ("level", "error"),
                        ("code", "NetStream.Publish.BadName"),
                        ("description", &format!("Rejected stream {SECRET}")),
                    ])
                } else {
                    object(&[("level", "status"), ("code", "NetStream.Publish.Start")])
                };
                reply(&mut socket, 1, "onStatus", 0.0, fields)?;
            }
            "deleteStream" => return Ok(()),
            _ => {}
        }
    }
}
fn trial(spaced: bool, fatal: bool) {
    let temporary = tempfile::tempdir().unwrap();
    let logs = temporary.path().join("logs");
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || serve(listener, fatal));
    let key = if spaced {
        format!("  {SECRET}  ")
    } else {
        SECRET.into()
    };
    let output = Command::new(env!("CARGO_BIN_EXE_midulive"))
        .args([
            "--windows-live",
            "--rtmp",
            &format!("rtmp://{address}/live"),
            "--source",
            "test",
            "--audio",
            "silence",
            "--size",
            "320x180",
            "--seconds",
            "1",
        ])
        .env("MIDULIVE_STREAM_KEY", key)
        .env("MIDULIVE_LOG_DIR", &logs)
        .output()
        .unwrap();
    server.join().unwrap().unwrap();
    assert_eq!(
        output.status.success(),
        !fatal,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let console = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let persisted = fs::read_dir(&logs)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect::<String>();
    assert!(!console.contains(SECRET), "Stream key leaked to console");
    assert!(
        !persisted.contains(SECRET),
        "Stream key leaked to persisted logs"
    );
}
#[test]
fn ignored_legacy_server_errors_do_not_expose_the_stream_key() {
    trial(false, false);
}
#[test]
fn fatal_server_errors_redact_the_trimmed_wire_key() {
    trial(true, true);
}
