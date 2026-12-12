//! Streaming FLV file output using the same encoded packets as RTMP.

use super::flv::{MediaPacket, PacketKind, amf_decode_all};
use std::io::{self, Write};

/// Sequential FLV sink. Existing files are managed by the caller; this type never truncates paths.
pub struct FlvWriter<W: Write> {
    writer: W,
    has_audio: bool,
    has_video: bool,
    last_audio: Option<u32>,
    last_video: Option<u32>,
}

impl<W: Write> FlvWriter<W> {
    pub fn new(mut writer: W, has_audio: bool, has_video: bool) -> io::Result<Self> {
        let flags = (u8::from(has_audio) << 2) | u8::from(has_video);
        writer.write_all(&[b'F', b'L', b'V', 1, flags, 0, 0, 0, 9, 0, 0, 0, 0])?;
        Ok(Self {
            writer,
            has_audio,
            has_video,
            last_audio: None,
            last_video: None,
        })
    }

    /// Write an encoded packet, rejecting unsupported tracks and per-stream timestamp rollback
    /// before writing any bytes. Audio and video may arrive interleaved with different timestamps.
    pub fn write_packet(&mut self, packet: &MediaPacket) -> io::Result<()> {
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidInput, message);
        if packet.track != 0 {
            return Err(invalid(
                "FLV recording supports only the primary audio and video tracks",
            ));
        }
        let last = match packet.kind {
            PacketKind::Audio if self.has_audio => self.last_audio,
            PacketKind::Video if self.has_video => self.last_video,
            PacketKind::Script => None,
            _ => return Err(invalid("Packet stream is absent from the FLV header")),
        };
        if !packet.header && last.is_some_and(|last| packet.ts_ms < last) {
            return Err(invalid("FLV stream timestamps must not move backwards"));
        }
        // RTMP metadata includes @setDataFrame; the file tag starts directly with onMetaData.
        let metadata = if packet.kind == PacketKind::Script {
            let values = amf_decode_all(&packet.data);
            if values.first().and_then(super::flv::Amf::as_str) == Some("@setDataFrame") {
                let mut body = Vec::with_capacity(packet.data.len());
                for value in &values[1..] {
                    value.encode(&mut body);
                }
                Some(body)
            } else {
                None
            }
        } else {
            None
        };
        let data = metadata.as_deref().unwrap_or(&packet.data);
        if data.is_empty() || data.len() > 0xFF_FFFF {
            return Err(invalid("FLV tag payload must contain 1 to 16777215 bytes"));
        }
        let size = (data.len() as u32).to_be_bytes();
        let timestamp = packet.ts_ms.to_be_bytes();
        let header = [
            packet.kind.tag_type(),
            size[1],
            size[2],
            size[3],
            timestamp[1],
            timestamp[2],
            timestamp[3],
            timestamp[0],
            0,
            0,
            0,
        ];
        self.writer.write_all(&header)?;
        self.writer.write_all(data)?;
        self.writer
            .write_all(&(11 + data.len() as u32).to_be_bytes())?;
        if !packet.header {
            match packet.kind {
                PacketKind::Audio => self.last_audio = Some(packet.ts_ms),
                PacketKind::Video => self.last_video = Some(packet.ts_ms),
                PacketKind::Script => {}
            }
        }
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }

    pub fn into_inner(mut self) -> io::Result<W> {
        self.flush()?;
        Ok(self.writer)
    }
}

#[cfg(test)]
mod tests {
    use super::super::flv::{self, Amf, StreamInfo};
    use super::*;

    #[test]
    fn tags_preserve_payload_extended_timestamp_and_previous_size() {
        let mut file = FlvWriter::new(Vec::new(), true, true).unwrap();
        let audio = flv::audio_frame_track(&[1, 2, 3], 0x12345678, 0);
        file.write_packet(&audio).unwrap();
        let bytes = file.into_inner().unwrap();
        assert_eq!(&bytes[..13], b"FLV\x01\x05\0\0\0\x09\0\0\0\0");
        assert_eq!(
            &bytes[13..24],
            &[8, 0, 0, 5, 0x34, 0x56, 0x78, 0x12, 0, 0, 0]
        );
        assert_eq!(&bytes[24..29], &audio.data[..]);
        assert_eq!(&bytes[29..], &16u32.to_be_bytes());
    }

    #[test]
    fn metadata_is_file_form_and_interleaving_is_per_stream() {
        let mut file = FlvWriter::new(Vec::new(), true, true).unwrap();
        let info = StreamInfo {
            width: 1280,
            height: 720,
            fps: 30,
            video_kbps: 4000,
            audio_kbps: 128,
            hevc: false,
        };
        file.write_packet(&flv::metadata_packet(&info)).unwrap();
        let first_end = file.writer.len();
        let metadata = amf_decode_all(&file.writer[24..first_end - 4]);
        assert_eq!(metadata.first().and_then(Amf::as_str), Some("onMetaData"));
        file.write_packet(&flv::audio_frame_track(&[1], 100, 0))
            .unwrap();
        file.write_packet(&flv::video_frame(&[0, 0, 0, 1, 0x65], true, 90, 0, false))
            .unwrap();
        assert!(file.flush().is_ok());
    }

    #[test]
    fn rejected_packet_does_not_mutate_output() {
        let mut file = FlvWriter::new(Vec::new(), true, false).unwrap();
        file.write_packet(&flv::audio_frame_track(&[1], 100, 0))
            .unwrap();
        let original = file.writer.clone();
        let mut invalid = vec![
            flv::audio_frame_track(&[1], 99, 0),
            flv::audio_frame_track(&[1], 100, 1),
        ];
        invalid.push(flv::video_frame(&[0, 0, 0, 1, 0x65], true, 100, 0, false));
        let mut empty = flv::audio_frame_track(&[], 100, 0);
        empty.data = bytes::Bytes::new();
        invalid.push(empty);
        for packet in invalid {
            assert_eq!(
                file.write_packet(&packet).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(file.writer, original);
        }
    }
}
