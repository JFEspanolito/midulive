//! Windows session audio uses the safe native WASAPI and AAC interfaces.
//!
//! Both objects stay on the session thread. The native crate owns COM, native
//! buffers, conversion and transform lifetime; this application contains no FFI.
pub use platform_windows::{AacEncoder, WasapiCapture};

/// Two endpoint streams share one bounded, QPC-aligned stereo ring buffer.
pub struct AudioMixer {
    origin_ns: u64,
    emitted: u64,
    accepted_end: [i128; 2],
    pending: Vec<f32>,
}

impl AudioMixer {
    const FRAMES: usize = 96_000;

    pub fn new(origin_ns: u64) -> Self {
        Self { origin_ns, emitted: 0, accepted_end: [0; 2], pending: vec![0.0; Self::FRAMES * 2] }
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
            self.pending[to] += pcm[from];
            self.pending[to + 1] += pcm[from + 1];
        }
        self.accepted_end[source] = end;
        Ok(())
    }

    pub fn take(&mut self, frames: usize) -> Vec<f32> {
        let frames = frames.min(Self::FRAMES);
        let mut pcm = Vec::with_capacity(frames * 2);
        for frame in self.emitted..self.emitted + frames as u64 {
            let index = (frame % Self::FRAMES as u64) as usize * 2;
            pcm.push(self.pending[index].clamp(-1.0, 1.0));
            pcm.push(self.pending[index + 1].clamp(-1.0, 1.0));
            self.pending[index..index + 2].fill(0.0);
        }
        self.emitted += frames as u64;
        pcm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_devices_mix_on_one_clock_with_silence_and_clipping() {
        let mut mixer = AudioMixer::new(1_000_000_000);
        mixer.push(0, 1_000_000_000, &[0.25, -0.25, 0.8, -0.8]).unwrap();
        mixer.push(1, 1_000_000_000, &[0.5, -0.5, 0.8, -0.8]).unwrap();
        assert_eq!(mixer.take(3), vec![0.75, -0.75, 1.0, -1.0, 0.0, 0.0]);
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
}
