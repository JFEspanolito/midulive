//! Ordered, bounded session output supporting FLV/MP4 local recording and decoupled RTMP streaming.
#![allow(dead_code)]
use super::{
    flv::{MediaPacket, PacketKind, StreamInfo},
    flv_file::FlvWriter,
    recorder::Mp4Writer,
    rtmp::RtmpClient,
};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, TrySendError};
use platform_windows::AAC_AUDIO_SPECIFIC_CONFIG;
use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DestState {
    Connecting,
    Live,
    Reconnecting { attempt: u32, error: String },
    Failed(String),
    Stopped,
}

enum LocalRecorder {
    Flv(FlvWriter<BufWriter<File>>),
    Mp4Pending {
        path: PathBuf,
        width: u32,
        height: u32,
        fps: u32,
        video_kbps: u32,
        audio_kbps: u32,
        buffered_audio: Vec<(Vec<u8>, u64)>,
    },
    Mp4(Mp4Writer),
}

impl LocalRecorder {
    fn open(path: &Path, info: &StreamInfo) -> Result<Self> {
        if is_mp4_path(path) {
            if path.exists() {
                anyhow::bail!("Cannot create recording (existing files are never overwritten)");
            }
            Ok(Self::Mp4Pending {
                path: path.to_path_buf(),
                width: info.width,
                height: info.height,
                fps: info.fps,
                video_kbps: info.video_kbps,
                audio_kbps: info.audio_kbps,
                buffered_audio: Vec::new(),
            })
        } else {
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .context("Cannot create recording (existing files are never overwritten)")?;
            let flv = FlvWriter::new(BufWriter::new(file), true, true)?;
            Ok(Self::Flv(flv))
        }
    }

    fn write_packet(&mut self, packet: &MediaPacket) -> Result<()> {
        match self {
            Self::Flv(flv) => flv
                .write_packet(packet)
                .context("Recording write failed"),
            Self::Mp4Pending {
                path,
                width,
                height,
                fps,
                video_kbps,
                audio_kbps,
                buffered_audio,
            } => {
                match packet.kind {
                    PacketKind::Video if packet.header && packet.data.len() > 5 => {
                        let avcc_config = &packet.data[5..];
                        let mut mp4 = Mp4Writer::create(
                            path,
                            *width,
                            *height,
                            *fps,
                            *video_kbps * 1000,
                            *audio_kbps * 1000,
                            Some(avcc_config),
                            &AAC_AUDIO_SPECIFIC_CONFIG,
                        )
                        .context("Cannot create MP4 recording")?;
                        for (aac, pts_ns) in buffered_audio.drain(..) {
                            mp4.write_audio_aac(&aac, pts_ns)?;
                        }
                        *self = Self::Mp4(mp4);
                    }
                    PacketKind::Audio if !packet.header && packet.data.len() > 2 => {
                        if buffered_audio.len() < 256 {
                            buffered_audio.push((
                                packet.data[2..].to_vec(),
                                packet.ts_ms as u64 * 1_000_000,
                            ));
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
            Self::Mp4(mp4) => {
                let pts_ns = packet.ts_ms as u64 * 1_000_000;
                match packet.kind {
                    PacketKind::Video if !packet.header && packet.data.len() > 5 => {
                        mp4.write_video_avcc(&packet.data[5..], pts_ns, packet.keyframe)
                            .context("MP4 video write failed")?;
                    }
                    PacketKind::Audio if !packet.header && packet.data.len() > 2 => {
                        mp4.write_audio_aac(&packet.data[2..], pts_ns)
                            .context("MP4 audio write failed")?;
                    }
                    _ => {}
                }
                Ok(())
            }
        }
    }

    fn finish(self) -> Result<()> {
        match self {
            Self::Flv(flv) => {
                let mut writer = flv.into_inner()?;
                writer.flush()?;
                writer.get_ref().sync_all()?;
                Ok(())
            }
            Self::Mp4Pending { .. } => Ok(()),
            Self::Mp4(mut mp4) => mp4.finish().context("MP4 finalization failed"),
        }
    }
}

fn is_mp4_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
}

enum StreamCommand {
    Packet(MediaPacket),
    Finish,
}

struct StreamSender {
    tx: Sender<StreamCommand>,
    error: Arc<Mutex<Option<String>>>,
    worker: Option<JoinHandle<()>>,
    awaiting_keyframe: bool,
}

impl StreamSender {
    fn start(client: RtmpClient, server: String, key: String) -> Result<Self> {
        let (tx, rx) = crossbeam_channel::bounded(256);
        let error = Arc::new(Mutex::new(None));
        let worker_error = error.clone();
        let worker = thread::Builder::new()
            .name("windows-rtmp-out".into())
            .spawn(move || {
                if let Err(err) = run_rtmp_worker(client, &server, &key, rx) {
                    *worker_error.lock().unwrap_or_else(|p| p.into_inner()) =
                        Some(format!("{err:#}"));
                }
            })?;
        Ok(Self {
            tx,
            error,
            worker: Some(worker),
            awaiting_keyframe: false,
        })
    }

    fn send(&mut self, packet: &MediaPacket) -> Result<()> {
        if let Some(err) = self.error.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            anyhow::bail!("{err}");
        }
        // Never drop headers or audio; drop non-keyframe video on queue pressure and wait for next IDR.
        if packet.kind == PacketKind::Video && !packet.header {
            if self.awaiting_keyframe && !packet.keyframe {
                return Ok(());
            }
            match self.tx.try_send(StreamCommand::Packet(packet.clone())) {
                Ok(()) => {
                    self.awaiting_keyframe = false;
                }
                Err(TrySendError::Full(_)) => {
                    self.awaiting_keyframe = true;
                }
                Err(TrySendError::Disconnected(_)) => {
                    if let Some(err) = self.error.lock().unwrap_or_else(|p| p.into_inner()).clone() {
                        anyhow::bail!("{err}");
                    }
                    anyhow::bail!("RTMP sender stopped unexpectedly");
                }
            }
        } else {
            self.tx
                .send(StreamCommand::Packet(packet.clone()))
                .map_err(|_| anyhow::anyhow!("RTMP sender disconnected"))?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        let _ = self.tx.send(StreamCommand::Finish);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(err) = self.error.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            anyhow::bail!("{err}");
        }
        Ok(())
    }
}

fn run_rtmp_worker(
    mut client: RtmpClient,
    server: &str,
    key: &str,
    rx: Receiver<StreamCommand>,
) -> Result<()> {
    let mut cached_script: Option<MediaPacket> = None;
    let mut cached_video_header: Option<MediaPacket> = None;
    let mut cached_audio_header: Option<MediaPacket> = None;
    let mut awaiting_keyframe = false;

    while let Ok(cmd) = rx.recv() {
        let packet = match cmd {
            StreamCommand::Packet(p) => p,
            StreamCommand::Finish => break,
        };
        if packet.header {
            match packet.kind {
                PacketKind::Script => cached_script = Some(packet.clone()),
                PacketKind::Video => cached_video_header = Some(packet.clone()),
                PacketKind::Audio => cached_audio_header = Some(packet.clone()),
            }
        } else if awaiting_keyframe && packet.kind == PacketKind::Video {
            if !packet.keyframe {
                continue;
            }
            awaiting_keyframe = false;
        }

        if let Err(err) = send_and_poll(&mut client, &packet) {
            log::warn!("RTMP send error, attempting reconnect: {err:#}");
            client.close();
            client = reconnect_rtmp(
                server,
                key,
                cached_script.as_ref(),
                cached_video_header.as_ref(),
                cached_audio_header.as_ref(),
            )?;
            awaiting_keyframe = true;
            if packet.kind == PacketKind::Video && packet.keyframe {
                awaiting_keyframe = false;
                send_and_poll(&mut client, &packet)?;
            }
        }
    }

    let _ = client.flush_pending();
    client.close();
    Ok(())
}

fn send_and_poll(client: &mut RtmpClient, packet: &MediaPacket) -> Result<()> {
    client.queue_media(packet);
    client.flush_pending().context("RTMP write failed")?;
    client
        .poll_incoming()
        .context("RTMP server disconnected or rejected the stream")?;
    Ok(())
}

fn reconnect_rtmp(
    server: &str,
    key: &str,
    script: Option<&MediaPacket>,
    video_header: Option<&MediaPacket>,
    audio_header: Option<&MediaPacket>,
) -> Result<RtmpClient> {
    const DELAYS_MS: [u64; 5] = [500, 1000, 2000, 4000, 5000];
    let mut last_err = None;
    for delay in DELAYS_MS {
        thread::sleep(Duration::from_millis(delay));
        match RtmpClient::connect(server, key, false) {
            Ok(mut client) => {
                let mut ok = true;
                for header in [script, video_header, audio_header].into_iter().flatten() {
                    if let Err(err) = send_and_poll(&mut client, header) {
                        last_err = Some(anyhow::Error::from(err));
                        ok = false;
                        break;
                    }
                }
                if ok {
                    log::info!("RTMP reconnected successfully");
                    return Ok(client);
                }
                client.close();
            }
            Err(err) => {
                last_err = Some(anyhow::Error::from(err));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("RTMP reconnect failed")))
}

pub struct Output {
    recording: Option<LocalRecorder>,
    stream: Option<StreamSender>,
}

impl Output {
    pub fn open(
        record: Option<&Path>,
        server: Option<&str>,
        key: &str,
        info: &StreamInfo,
    ) -> Result<Self> {
        // Connect before creating the file: a rejected destination must not leave a misleading recording.
        let stream = server
            .map(|srv| {
                let client = RtmpClient::connect(srv, key, false)
                    .context("RTMP connection failed")?;
                StreamSender::start(client, srv.to_string(), key.to_string())
            })
            .transpose()?;
        let recording = record
            .map(|path| LocalRecorder::open(path, info))
            .transpose()?;
        Ok(Self { recording, stream })
    }

    pub fn write(&mut self, packet: &MediaPacket) -> Result<()> {
        if let Some(recording) = &mut self.recording {
            recording.write_packet(packet)?;
        }
        if let Some(stream) = &mut self.stream {
            stream.send(packet)?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        let rec_res = self
            .recording
            .take()
            .map(LocalRecorder::finish)
            .transpose()
            .map(|_| ());
        let stream_res = self
            .stream
            .take()
            .map(StreamSender::finish)
            .transpose()
            .map(|_| ());
        rec_res?;
        stream_res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    #[test]
    fn detects_mp4_extension_case_insensitively() {
        assert!(is_mp4_path(Path::new("capture.mp4")));
        assert!(is_mp4_path(Path::new("C:\\Videos\\STREAM.MP4")));
        assert!(!is_mp4_path(Path::new("capture.flv")));
        assert!(!is_mp4_path(Path::new("capture")));
    }

    #[test]
    fn stream_sender_drops_delta_video_until_keyframe_when_full() {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let error = Arc::new(Mutex::new(None));
        let mut sender = StreamSender {
            tx: tx.clone(),
            error,
            worker: None,
            awaiting_keyframe: false,
        };
        let delta = MediaPacket {
            kind: PacketKind::Video,
            ts_ms: 33,
            data: Bytes::from_static(&[0x27, 1, 0, 0, 0, 1]),
            keyframe: false,
            header: false,
            track: 0,
        };
        let keyframe = MediaPacket {
            keyframe: true,
            ts_ms: 66,
            ..delta.clone()
        };
        // Fill channel with 1st packet, 2nd delta triggers awaiting_keyframe.
        sender.send(&delta).unwrap();
        sender.send(&delta).unwrap();
        assert!(sender.awaiting_keyframe);
        // Drain channel, then another delta is still skipped until a keyframe arrives.
        let _ = rx.recv().unwrap();
        sender.send(&delta).unwrap();
        assert!(rx.try_recv().is_err());
        sender.send(&keyframe).unwrap();
        assert!(!sender.awaiting_keyframe);
        assert_eq!(rx.recv().unwrap().kind(), PacketKind::Video);
    }

    trait PacketKindExt {
        fn kind(&self) -> PacketKind;
    }
    impl PacketKindExt for StreamCommand {
        fn kind(&self) -> PacketKind {
            match self {
                StreamCommand::Packet(p) => p.kind,
                StreamCommand::Finish => PacketKind::Script,
            }
        }
    }
}
