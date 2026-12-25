use crate::opus::{Decoder, Encoder, FRAME_SAMPLES};

pub struct VolumeFilter {
    decoder: Decoder,
    encoder: Encoder,
    channels: usize,
    volume: Option<f32>,
    samples: Vec<f32>,
}

impl VolumeFilter {
    pub fn new(bitrate: i32, channels: usize) -> Result<Self, String> {
        Ok(Self {
            decoder: Decoder::new(None)?,
            encoder: Encoder::new(bitrate, channels)?,
            channels,
            volume: None,
            samples: Vec::new(),
        })
    }

    pub fn process(&mut self, packet: &[u8], volume: f32) -> Result<Vec<u8>, String> {
        if !self.decoder.decode(packet, &mut self.samples) {
            return Err("Damaged Opus packet".into());
        }

        if self.samples.len() != FRAME_SAMPLES * 2 {
            return Err("Packet doesn't contain 20 milliseconds of audio".into());
        }

        // Moving to the new volume over the whole packet avoids a click
        let start = self.volume.replace(volume).unwrap_or(volume);
        let step = (volume - start) / FRAME_SAMPLES as f32;

        for (number, pair) in self.samples.chunks_exact_mut(2).enumerate() {
            let gain = start + step * (number + 1) as f32;

            for sample in pair {
                *sample = (*sample * gain).clamp(-1.0, 1.0);
            }
        }

        if self.channels == 2 {
            return self.encoder.encode(&self.samples);
        }

        let mono: Vec<f32> = self.samples.chunks_exact(2).map(|pair| (pair[0] + pair[1]) / 2.0).collect();
        self.encoder.encode(&mono)
    }
}
