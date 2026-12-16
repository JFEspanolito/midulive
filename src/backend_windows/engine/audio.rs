//! Windows session audio uses the safe native WASAPI and AAC interfaces.
//!
//! Both objects stay on the session thread. The native crate owns COM, native
//! buffers, conversion and transform lifetime; this application contains no FFI.
pub use platform_windows::{AacEncoder, WasapiCapture};
use super::voice::{Limiter, VoiceChain};
#[cfg(test)]
use super::voice::LIMITER_CEILING;

/// Input (0) and system output (1) controls, matching the Mac 0..2 volume range.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SourceControl {
    pub gain: f32,
    pub muted: bool,
}
impl Default for SourceControl {
    fn default() -> Self { Self { gain: 1.0, muted: false } }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AudioControls {
    pub sources: [SourceControl; 2],
}
impl AudioControls {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.sources.iter().all(|s| s.gain.is_finite() && (0.0..=2.0).contains(&s.gain)), "Audio gain must be within 0-2");
        Ok(())
    }
}

/// Two endpoint streams share one bounded, QPC-aligned stereo ring buffer.
pub struct AudioMixer {
    origin_ns: u64,
    emitted: u64,
    accepted_end: [i128; 2],
    pending: [Vec<f32>; 2],
    controls: AudioControls,
    peaks: [[f32; 2]; 2],
    mix_peak: f32,
    voice_processing: bool,
    voice_chain: VoiceChain,
    limiter: Limiter,
}

impl AudioMixer {
    const FRAMES: usize = 96_000;

    pub fn new(origin_ns: u64) -> Self {
        Self {
            origin_ns,
            emitted: 0,
            accepted_end: [0; 2],
            pending: std::array::from_fn(|_| vec![0.0; Self::FRAMES * 2]),
            controls: AudioControls::default(),
            peaks: [[0.0; 2]; 2],
            mix_peak: 0.0,
            voice_processing: false,
            voice_chain: VoiceChain::default(),
            limiter: Limiter::default(),
        }
    }

    /// Enables microphone high-pass + compressor and master -1 dBFS lookahead limiter.
    pub fn set_voice_processing(&mut self, enabled: bool) {
        if self.voice_processing != enabled {
            self.voice_processing = enabled;
            self.voice_chain.reset();
            self.limiter.reset();
        }
    }

    pub fn push(&mut self, source: usize, qpc_ns: u64, pcm: &[f32]) -> anyhow::Result<()> {
        anyhow::ensure!(source < 2 && pcm.len() % 2 == 0 && pcm.iter().all(|v| v.is_finite()), "Invalid mixed audio packet");
        let start = (i128::from(qpc_ns) - i128::from(self.origin_ns)) * 48_000 / 1_000_000_000;
        let end = start + (pcm.len() / 2) as i128;
        let first = start.max(self.emitted as i128).max(self.accepted_end[source]);
        if end <= first { return Ok(()); }
        anyhow::ensure!(end <= self.emitted as i128 + Self::FRAMES as i128, "Audio packet exceeds the bounded mixing window");
        for frame in first..end {
            let from = ((frame - start) as usize) * 2;
            let to = (frame as u64 % Self::FRAMES as u64) as usize * 2;
            self.pending[source][to] = pcm[from];
            self.pending[source][to + 1] = pcm[from + 1];
        }
        if self.voice_processing && source == 0 && end > first {
            for frame in first..end {
                let idx = (frame as u64 % Self::FRAMES as u64) as usize * 2;
                let mut pair = [[self.pending[0][idx], self.pending[0][idx + 1]]];
                self.voice_chain.process(&mut pair);
                self.pending[0][idx] = pair[0][0];
                self.pending[0][idx + 1] = pair[0][1];
            }
        }
        self.accepted_end[source] = end;
        Ok(())
    }

    pub fn set_controls(&mut self, controls: AudioControls) -> anyhow::Result<()> {
        controls.validate()?;
        self.controls = controls;
        Ok(())
    }

    /// Post-gain stereo peaks before final mix clipping, consumed once per UI poll.
    pub fn take_peaks(&mut self) -> [[f32; 2]; 2] {
        std::mem::take(&mut self.peaks)
    }

    pub fn take_mix_peak(&mut self) -> f32 {
        std::mem::take(&mut self.mix_peak)
    }

    /// Legacy single-source capture keeps its existing sample values at neutral gain.
    pub fn process_source(&mut self, source: usize, pcm: &mut [f32]) {
        let control = self.controls.sources[source];
        for (index, sample) in pcm.iter_mut().enumerate() {
            *sample = if control.muted { 0.0 } else { *sample * control.gain };
            self.peaks[source][index % 2] = self.peaks[source][index % 2].max(sample.abs());
        }
    }

    pub fn take(&mut self, frames: usize) -> Vec<f32> {
        let frames = frames.min(Self::FRAMES);
        let mut pcm = Vec::with_capacity(frames * 2);
        for frame in self.emitted..self.emitted + frames as u64 {
            let index = (frame % Self::FRAMES as u64) as usize * 2;
            for channel in 0..2 {
                let mut mixed = 0.0;
                for source in 0..2 {
                    let control = self.controls.sources[source];
                    let sample = if control.muted { 0.0 } else { self.pending[source][index + channel] * control.gain };
                    self.peaks[source][channel] = self.peaks[source][channel].max(sample.abs());
                    mixed += sample;
                    self.pending[source][index + channel] = 0.0;
                }
                self.mix_peak = self.mix_peak.max(mixed.abs());
                pcm.push(mixed.clamp(-1.0, 1.0));
            }
        }
        if self.voice_processing && !pcm.is_empty() {
            // SAFETY-free slice chunking via array conversion for Limiter::process.
            let mut frames_buf: Vec<[f32; 2]> = pcm
                .chunks_exact(2)
                .map(|c| [c[0], c[1]])
                .collect();
            self.limiter.process(&mut frames_buf);
            for (dst, src) in pcm.chunks_exact_mut(2).zip(frames_buf) {
                dst[0] = src[0];
                dst[1] = src[1];
            }
        }
        self.emitted += frames as u64;
        pcm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_mute_and_meter_changes_preserve_the_mixing_clock() {
        let mut mixer = AudioMixer::new(0);
        mixer.push(0, 0, &[0.75, -0.25, 0.5, -0.5]).unwrap();
        mixer.push(1, 0, &[0.25; 4]).unwrap();
        let mut controls = AudioControls::default();
        controls.sources[0].gain = 2.0;
        controls.sources[1].muted = true;
        mixer.set_controls(controls).unwrap();
        assert_eq!(mixer.take(1), vec![1.0, -0.5]);
        assert_eq!(mixer.take_mix_peak(), 1.5);
        assert_eq!(mixer.take_peaks(), [[1.5, 0.5], [0.0, 0.0]]);
        assert_eq!(mixer.take_peaks(), [[0.0; 2]; 2]);
        controls.sources[0].muted = true;
        controls.sources[1].muted = false;
        mixer.set_controls(controls).unwrap();
        assert_eq!(mixer.take(2), vec![0.25, 0.25, 0.0, 0.0]);
        assert_eq!(mixer.take_peaks(), [[0.0; 2], [0.25; 2]]);
        let mut invalid = controls;
        invalid.sources[0].gain = f32::NAN;
        assert!(mixer.set_controls(invalid).is_err());
        assert_eq!(mixer.controls, controls);
        for gain in [-0.1, 2.1, f32::INFINITY] {
            invalid.sources[0].gain = gain;
            assert!(mixer.set_controls(invalid).is_err());
        }
    }

    #[test]
    fn legacy_single_source_pcm_is_unchanged_at_neutral_controls() {
        let mut mixer = AudioMixer::new(0);
        let original = vec![0.2, -0.6, 1.2, -1.1];
        for source in 0..2 {
            let mut pcm = original.clone();
            mixer.process_source(source, &mut pcm);
            assert_eq!(pcm, original);
        }
        assert_eq!(mixer.take_peaks(), [[1.2, 1.1]; 2]);
    }

    #[test]
    fn selected_devices_mix_on_one_clock_with_silence_and_clipping() {
        let mut mixer = AudioMixer::new(1_000_000_000);
        mixer.push(0, 1_000_000_000, &[0.25, -0.25, 0.8, -0.8]).unwrap();
        mixer.push(1, 1_000_000_000, &[0.5, -0.5, 0.8, -0.8]).unwrap();
        assert_eq!(mixer.take(3), vec![0.75, -0.75, 1.0, -1.0, 0.0, 0.0]);
        assert_eq!(mixer.take_mix_peak(), 1.6);
        // Previously emitted packets and repeated packets cannot be added twice.
        mixer.push(0, 1_000_000_000, &[1.0; 4]).unwrap();
        assert_eq!(mixer.take(1), vec![0.0; 2]);
        let mut single = AudioMixer::new(0);
        single.push(0, 0, &[0.3; 4]).unwrap();
        single.push(0, 0, &[0.3; 4]).unwrap();
        assert_eq!(single.take(3), vec![0.3, 0.3, 0.3, 0.3, 0.0, 0.0]);
        let mut off = AudioMixer::new(0);
        assert_eq!(off.take(4), vec![0.0; 8]);
        assert!(off.push(0, 3_000_000_000, &[0.5; 2]).is_err());
        assert_eq!(off.take(1), vec![0.0; 2]);
    }

    #[test]
    fn voice_processing_limits_master_peaks_below_ceiling() {
        let mut mixer = AudioMixer::new(0);
        mixer.set_voice_processing(true);
        let loud = vec![0.99f32; 480 * 2];
        mixer.push(0, 0, &loud).unwrap();
        mixer.push(1, 0, &loud).unwrap();
        let out = mixer.take(480);
        assert!(out.iter().all(|&s| s.abs() <= LIMITER_CEILING + 0.002));
    }
}
