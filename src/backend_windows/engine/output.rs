//! Ordered, bounded-by-call session output using the shared wire formats.
use super::{flv::MediaPacket, flv_file::FlvWriter, rtmp::RtmpClient};
use anyhow::{Context, Result};
use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::Path,
};

pub struct Output {
    recording: Option<FlvWriter<BufWriter<File>>>,
    stream: Option<RtmpClient>,
}

impl Output {
    pub fn open(record: Option<&Path>, server: Option<&str>, key: &str) -> Result<Self> {
        // Connect before creating the file: a rejected destination must not leave a misleading recording.
        let stream = server
            .map(|server| RtmpClient::connect(server, key, false))
            .transpose()
            .context("RTMP connection failed")?;
        let recording = record
            .map(|path| {
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path)
                    .context("Cannot create recording (existing files are never overwritten)")?;
                FlvWriter::new(BufWriter::new(file), true, true).map_err(anyhow::Error::from)
            })
            .transpose()?;
        Ok(Self { recording, stream })
    }

    pub fn write(&mut self, packet: &MediaPacket) -> Result<()> {
        if let Some(recording) = &mut self.recording {
            recording
                .write_packet(packet)
                .context("Recording write failed")?;
        }
        if let Some(stream) = &mut self.stream {
            stream.queue_media(packet);
            // Flush every packet. A slow socket blocks the encoder instead of growing an unbounded queue.
            stream.flush_pending().context("RTMP write failed")?;
            stream
                .poll_incoming()
                .context("RTMP server disconnected or rejected the stream")?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        if let Some(recording) = self.recording.take() {
            let mut writer = recording.into_inner()?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
        }
        if let Some(mut stream) = self.stream.take() {
            stream.flush_pending()?;
            stream.close();
        }
        Ok(())
    }
}
