pub const TARGET_SAMPLE_RATE: u32 = 16_000;

pub struct MonoResampler {
    in_rate: u32,
    channels: usize,
    phase: f64,
    prev_sample: f32,
    has_prev: bool,
}

impl MonoResampler {
    pub fn new(in_rate: u32, channels: usize) -> Self {
        Self {
            in_rate: in_rate.max(1),
            channels: channels.max(1),
            phase: 0.0,
            prev_sample: 0.0,
            has_prev: false,
        }
    }

    pub fn push_interleaved(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        let frames = input.len() / self.channels;
        if frames == 0 {
            return;
        }

        if self.in_rate == TARGET_SAMPLE_RATE && self.channels == 1 {
            out.extend_from_slice(input);
            return;
        }

        let mut mono = Vec::with_capacity(frames);
        let inv_ch = 1.0 / (self.channels as f32);
        for frame in input.chunks_exact(self.channels) {
            let sum: f32 = frame.iter().copied().sum();
            mono.push(sum * inv_ch);
        }

        if self.in_rate == TARGET_SAMPLE_RATE {
            out.extend_from_slice(&mono);
            return;
        }

        let step = (self.in_rate as f64) / (TARGET_SAMPLE_RATE as f64);
        let mut pos = self.phase;

        while pos < (mono.len() as f64) {
            let idx = pos.floor() as isize;
            let frac = (pos - (idx as f64)) as f32;
            let s0 = if idx < 0 {
                if self.has_prev { self.prev_sample } else { mono[0] }
            } else {
                mono[idx as usize]
            };
            let s1_idx = idx + 1;
            let s1 = if s1_idx >= 0 && (s1_idx as usize) < mono.len() {
                mono[s1_idx as usize]
            } else {
                s0
            };
            out.push(s0 + (s1 - s0) * frac);
            pos += step;
        }

        self.phase = pos - (mono.len() as f64);
        if let Some(&last) = mono.last() {
            self.prev_sample = last;
            self.has_prev = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsamples_48khz_stereo_to_16khz_mono() {
        let mut r = MonoResampler::new(48_000, 2);
        let input: Vec<f32> = (0..48_000)
            .flat_map(|i| {
                let v = (i as f32 * 0.01).sin();
                [v, v]
            })
            .collect();
        let mut out = Vec::new();
        r.push_interleaved(&input, &mut out);
        assert!((out.len() as isize - 16_000).abs() <= 2);
    }

    #[test]
    fn passthrough_16khz_mono_is_exact() {
        let mut r = MonoResampler::new(16_000, 1);
        let input = vec![0.1, -0.2, 0.3, 0.4];
        let mut out = Vec::new();
        r.push_interleaved(&input, &mut out);
        assert_eq!(out, input);
    }
}
