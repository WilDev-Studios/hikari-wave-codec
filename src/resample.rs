//! Converts stereo audio to 48 kHz.

use std::f64::consts::PI;

use crate::opus::SAMPLE_RATE;

/// How many samples around each output sample are used. More is sharper, but slower.
const TAPS: f64 = 64.0;
const LANES: usize = 8;

/// A polyphase resampler, using a Kaiser-windowed sinc filter.
pub struct Resampler {
    pub rate: u32,
    up: usize,
    down: usize,
    taps: usize,
    filters: Vec<f32>,
    input: Vec<[f32; 2]>,
    phase: usize,
}

impl Resampler {
    pub fn new(rate: u32) -> Self {
        let divisor = greatest_common_divisor(rate, SAMPLE_RATE);
        let up = (SAMPLE_RATE / divisor) as usize;
        let down = (rate / divisor) as usize;

        // Lowering the rate also needs a lower cutoff, or high sounds would come back as noise
        let scale = (up as f64 / down as f64).min(1.0);
        let taps = ((TAPS / scale).ceil() as usize).next_multiple_of(LANES);
        let half = taps as f64 / 2.0;
        let cutoff = scale * 0.95;
        let mut filters = Vec::with_capacity(up * taps);

        for phase in 0..up {
            let filter: Vec<f64> = (0..taps)
                .map(|tap| {
                    let x = tap as f64 - half + 1.0 - phase as f64 / up as f64;
                    sinc(x * cutoff) * kaiser(x / half)
                })
                .collect();

            let sum: f64 = filter.iter().sum();
            filters.extend(filter.iter().map(|value| (value / sum) as f32));
        }

        Self { rate, up, down, taps, filters, input: vec![[0.0; 2]; taps / 2 - 1], phase: 0 }
    }

    /// Convert interleaved stereo samples, adding the result to `output`.
    pub fn process(&mut self, samples: &[f32], output: &mut Vec<f32>) {
        self.input.extend(samples.chunks_exact(2).map(|pair| [pair[0], pair[1]]));

        let mut start = 0;

        while start + self.taps <= self.input.len() {
            let filter = &self.filters[self.phase * self.taps..][..self.taps];
            let window = &self.input[start..][..self.taps];
            let mut sums = [[0.0; 2]; LANES];

            // Adding in lanes lets the compiler use SIMD
            for (filter, window) in filter.chunks_exact(LANES).zip(window.chunks_exact(LANES)) {
                for lane in 0..LANES {
                    sums[lane][0] += filter[lane] * window[lane][0];
                    sums[lane][1] += filter[lane] * window[lane][1];
                }
            }

            output.push(sums.iter().map(|sum| sum[0]).sum());
            output.push(sums.iter().map(|sum| sum[1]).sum());

            self.phase += self.down;
            start += self.phase / self.up;
            self.phase %= self.up;
        }

        self.input.drain(..start);
    }
}

fn greatest_common_divisor(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { greatest_common_divisor(b, a % b) }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 { 1.0 } else { (PI * x).sin() / (PI * x) }
}

fn kaiser(x: f64) -> f64 {
    const BETA: f64 = 9.0;

    let bessel = |x: f64| {
        let mut sum = 1.0;
        let mut term = 1.0;

        for k in 1..40 {
            term *= (x / 2.0 / f64::from(k)).powi(2);
            sum += term;
        }

        sum
    };

    bessel(BETA * (1.0 - x * x).max(0.0).sqrt()) / bessel(BETA)
}
