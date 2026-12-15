//! MP4 container muxing via Media Foundation `IMFSinkWriter` (H.264 + AAC passthrough).
use std::{marker::PhantomData, path::Path, rc::Rc};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, RPC_E_CHANGED_MODE},
        Media::MediaFoundation::*,
        System::Com::*,
    },
    core::{Error, HSTRING, Result},
};

struct Mp4Runtime {
    owns_com: bool,
    _thread: PhantomData<Rc<()>>,
}

impl Mp4Runtime {
    fn new() -> Result<Self> {
        // SAFETY: balanced COM initialization on the owning writer thread.
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status.is_err() && status != RPC_E_CHANGED_MODE {
            return Err(Error::from_hresult(status));
        }
        let owns_com = status.is_ok();
        // SAFETY: initialize MF before creating SinkWriter.
        if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
            if owns_com {
                // SAFETY: balances CoInitializeEx on the same thread.
                unsafe { CoUninitialize() };
            }
            return Err(error);
        }
        Ok(Self {
            owns_com,
            _thread: PhantomData,
        })
    }
}

impl Drop for Mp4Runtime {
    fn drop(&mut self) {
        // SAFETY: balanced with MFStartup in Mp4Runtime::new.
        let _ = unsafe { MFShutdown() };
        if self.owns_com {
            // SAFETY: balanced with CoInitializeEx on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Thread-bound MP4 file muxer accepting already-encoded AVCC H.264 and raw AAC packets.
pub struct Mp4Writer {
    writer: IMFSinkWriter,
    video_stream: u32,
    audio_stream: u32,
    fps: u32,
    finished: bool,
    _runtime: Mp4Runtime,
}

impl Mp4Writer {
    /// Creates a new MP4 file at `path`. Fails if `path` already exists (never overwrites).
    pub fn create(
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
        video_bitrate: u32,
        audio_bitrate: u32,
        avcc_sequence_header: Option<&[u8]>,
        aac_specific_config: &[u8; 2],
    ) -> Result<Self> {
        if path.exists() {
            return Err(Error::new(
                E_INVALIDARG,
                "Refusing to overwrite existing MP4 file",
            ));
        }
        let runtime = Mp4Runtime::new()?;
        let wide_path = HSTRING::from(path.as_os_str());

        // SAFETY: MF and COM are initialized; create SinkWriter configured for MPEG-4 container.
        let writer = unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(|| Error::from_hresult(E_FAIL))?;
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            MFCreateSinkWriterFromURL(&wide_path, None, Some(&attrs))?
        };

        // SAFETY: configure H.264 passthrough stream (Annex B input -> MP4 H.264 track).
        let video_stream = unsafe {
            let vtype = MFCreateMediaType()?;
            vtype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            vtype.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            vtype.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
            vtype.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
            vtype.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
            vtype.SetUINT32(&MF_MT_INTERLACE_MODE, 2)?;
            vtype.SetUINT32(&MF_MT_AVG_BITRATE, video_bitrate)?;
            if let Some(avcc) = avcc_sequence_header {
                let annex_b = avcc_config_to_annex_b(avcc);
                if !annex_b.is_empty() {
                    vtype.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &annex_b)?;
                }
            }
            let stream_idx = writer.AddStream(&vtype)?;
            writer.SetInputMediaType(stream_idx, &vtype, None)?;
            stream_idx
        };

        // SAFETY: configure AAC-LC passthrough stream (raw AAC frames -> MP4 audio track).
        let audio_stream = unsafe {
            let atype = MFCreateMediaType()?;
            atype.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            atype.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            atype.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
            atype.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            atype.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            atype.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, audio_bitrate / 8)?;
            atype.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            atype.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
            // 12-byte HEAACWAVEINFO extension (payload_type=0, profile=0x29, rest=0) + 2-byte ASC.
            let mut user_data = [0u8; 14];
            user_data[2] = 0x29;
            user_data[12..14].copy_from_slice(aac_specific_config);
            atype.SetBlob(&MF_MT_USER_DATA, &user_data)?;
            let stream_idx = writer.AddStream(&atype)?;
            writer.SetInputMediaType(stream_idx, &atype, None)?;
            stream_idx
        };

        // SAFETY: both streams are configured; begin writing the MP4 container.
        unsafe { writer.BeginWriting()? };

        Ok(Self {
            writer,
            video_stream,
            audio_stream,
            fps: fps.max(1),
            finished: false,
            _runtime: runtime,
        })
    }

    /// Writes an AVCC-formatted H.264 access unit at `pts_ns`.
    pub fn write_video_avcc(&mut self, avcc_data: &[u8], pts_ns: u64, keyframe: bool) -> Result<()> {
        if self.finished {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let annex_b = avcc_sample_to_annex_b(avcc_data);
        if annex_b.is_empty() {
            return Ok(());
        }
        let duration_100ns = (10_000_000 / self.fps) as i64;
        self.write_sample(
            self.video_stream,
            &annex_b,
            (pts_ns / 100) as i64,
            duration_100ns,
            keyframe,
        )
    }

    /// Writes a raw AAC access unit at `pts_ns`.
    pub fn write_audio_aac(&mut self, aac_data: &[u8], pts_ns: u64) -> Result<()> {
        if self.finished || aac_data.is_empty() {
            return Ok(());
        }
        // 1024 samples at 48 kHz ≈ 21.333 ms = 213_333 100ns units.
        let duration_100ns = 213_333i64;
        self.write_sample(
            self.audio_stream,
            aac_data,
            (pts_ns / 100) as i64,
            duration_100ns,
            true,
        )
    }

    fn write_sample(
        &self,
        stream_index: u32,
        bytes: &[u8],
        time_100ns: i64,
        duration_100ns: i64,
        clean_point: bool,
    ) -> Result<()> {
        // SAFETY: allocate MF buffer, copy owned bytes, unlock before WriteSample.
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            if ptr.is_null() {
                let _ = buffer.Unlock();
                return Err(Error::from_hresult(E_FAIL));
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time_100ns)?;
            sample.SetSampleDuration(duration_100ns)?;
            if clean_point {
                let _ = sample.SetUINT32(&MFSampleExtension_CleanPoint, 1);
            }
            self.writer.WriteSample(stream_index, &sample)
        }
    }

    /// Finalizes the MP4 moov atom and flushes the file to disk.
    pub fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        // SAFETY: valid IMFSinkWriter after BeginWriting.
        unsafe { self.writer.Finalize() }
    }
}

fn avcc_sample_to_annex_b(avcc: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(avcc.len());
    let mut i = 0;
    while i + 4 <= avcc.len() {
        let len = u32::from_be_bytes([avcc[i], avcc[i + 1], avcc[i + 2], avcc[i + 3]]) as usize;
        i += 4;
        if len == 0 || i + len > avcc.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&avcc[i..i + len]);
        i += len;
    }
    out
}

fn avcc_config_to_annex_b(config: &[u8]) -> Vec<u8> {
    if config.len() < 7 || config[0] != 1 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let num_sps = (config[5] & 0x1f) as usize;
    let mut pos = 6;
    for _ in 0..num_sps {
        if pos + 2 > config.len() {
            return out;
        }
        let len = u16::from_be_bytes([config[pos], config[pos + 1]]) as usize;
        pos += 2;
        if pos + len > config.len() {
            return out;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&config[pos..pos + len]);
        pos += len;
    }
    if pos >= config.len() {
        return out;
    }
    let num_pps = config[pos] as usize;
    pos += 1;
    for _ in 0..num_pps {
        if pos + 2 > config.len() {
            return out;
        }
        let len = u16::from_be_bytes([config[pos], config[pos + 1]]) as usize;
        pos += 2;
        if pos + len > config.len() {
            return out;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&config[pos..pos + len]);
        pos += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AAC_AUDIO_SPECIFIC_CONFIG, AacEncoder, VideoEncoder};

    #[test]
    fn writes_valid_mp4_header_and_refuses_overwrite() {
        let dir = std::env::temp_dir().join(format!(
            "midulive-mp4-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.mp4");

        let mut venc = VideoEncoder::new(320, 180, 30, 500_000).unwrap();
        let mut aenc = AacEncoder::new(128_000).unwrap();
        let bgra = vec![64u8; 320 * 180 * 4];
        let mut vframes = Vec::new();
        for i in 0..5u64 {
            vframes.extend(venc.encode_bgra(&bgra, 320 * 4, i * 33_333_300).unwrap());
        }
        vframes.extend(venc.finish().unwrap());

        let mut mp4 = Mp4Writer::create(
            &path,
            320,
            180,
            30,
            500_000,
            128_000,
            venc.sequence_header().as_deref(),
            &AAC_AUDIO_SPECIFIC_CONFIG,
        )
        .unwrap();

        for f in &vframes {
            mp4.write_video_avcc(&f.data, f.pts_ns, f.keyframe).unwrap();
        }
        let silence = vec![0.0f32; 1024 * 2];
        for i in 0..5u64 {
            for a in aenc.encode(&silence, i * 21_333_300).unwrap() {
                mp4.write_audio_aac(&a.data, a.pts_ns).unwrap();
            }
        }
        mp4.finish().unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() > 64);
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|w| w == b"moov"));

        // Must refuse to overwrite existing MP4 file.
        assert!(
            Mp4Writer::create(
                &path,
                320,
                180,
                30,
                500_000,
                128_000,
                None,
                &AAC_AUDIO_SPECIFIC_CONFIG,
            )
            .is_err()
        );

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
