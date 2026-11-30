use crate::resample::TARGET_SAMPLE_RATE;

pub struct VadSegmenter {
    soft_split_samples: usize,
    hard_split_samples: usize,
    pause_samples_needed: usize,
    silence_threshold: f32,
    buffer: Vec<f32>,
    trailing_silence_samples: usize,
    speech_detected_in_segment: bool,
}

impl Default for VadSegmenter {
    fn default() -> Self {
        Self::new(18.0, 28.5, 0.35, 0.012)
    }
}

impl VadSegmenter {
    pub fn new(
        soft_split_secs: f32,
        hard_split_secs: f32,
        pause_secs: f32,
        silence_threshold: f32,
    ) -> Self {
        let sr = TARGET_SAMPLE_RATE as f32;
        Self {
            soft_split_samples: (soft_split_secs * sr) as usize,
            hard_split_samples: (hard_split_secs * sr) as usize,
            pause_samples_needed: (pause_secs * sr) as usize,
            silence_threshold,
            buffer: Vec::with_capacity((hard_split_secs * sr) as usize),
            trailing_silence_samples: 0,
            speech_detected_in_segment: false,
        }
    }

    pub fn compute_rms(samples: &[f32]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
        (sum_sq / (samples.len() as f32)).sqrt().clamp(0.0, 1.0)
    }

    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        let mut completed = Vec::new();
        const FRAME: usize = 320;
        let mut offset = 0;

        while offset < samples.len() {
            let end = (offset + FRAME).min(samples.len());
            let frame = &samples[offset..end];
            let rms = Self::compute_rms(frame);
            if rms >= self.silence_threshold {
                self.speech_detected_in_segment = true;
                self.trailing_silence_samples = 0;
            } else {
                self.trailing_silence_samples += frame.len();
            }

            self.buffer.extend_from_slice(frame);
            offset = end;

            let hit_soft_pause = self.buffer.len() >= self.soft_split_samples
                && self.trailing_silence_samples >= self.pause_samples_needed;
            let hit_hard_cap = self.buffer.len() >= self.hard_split_samples;

            if hit_soft_pause || hit_hard_cap {
                if self.speech_detected_in_segment {
                    completed.push(std::mem::take(&mut self.buffer));
                } else {
                    self.buffer.clear();
                }
                self.trailing_silence_samples = 0;
                self.speech_detected_in_segment = false;
            }
        }
        completed
    }

    pub fn finish(&mut self) -> Option<Vec<f32>> {
        let has_speech = self.speech_detected_in_segment;
        self.trailing_silence_samples = 0;
        self.speech_detected_in_segment = false;
        let buf = std::mem::take(&mut self.buffer);
        if buf.is_empty() || !has_speech {
            None
        } else {
            Some(buf)
        }
    }

    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_long_speech_at_pause_and_hard_cap() {
        let mut vad = VadSegmenter::new(2.0, 4.0, 0.3, 0.01);
        let speech = vec![0.2f32; 16_000 * 2 + 3200];
        assert!(vad.push(&speech).is_empty());

        let silence = vec![0.0f32; 6400];
        let segs = vad.push(&silence);
        assert_eq!(segs.len(), 1);
        assert!(segs[0].len() >= 16_000 * 2);

        let continuous = vec![0.2f32; 16_000 * 4 + 8000];
        let segs2 = vad.push(&continuous);
        assert_eq!(segs2.len(), 1);
        assert_eq!(segs2[0].len(), 16_000 * 4);

        let tail = vad.finish();
        assert!(tail.is_some());
    }

    #[test]
    fn drops_pure_silence() {
        let mut vad = VadSegmenter::default();
        let silence = vec![0.0001f32; 16_000];
        assert!(vad.push(&silence).is_empty());
        assert!(vad.finish().is_none());
    }
}
