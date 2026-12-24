//! Turns any supported audio into Opus packets.

use symphonia::core::audio::{Channels, Position};
use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as MediaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;

use crate::opus::{self, FRAME_SAMPLES, SAMPLE_RATE};
use crate::resample::Resampler;

/// How many packets in a row can be damaged before giving up.
const MAX_DAMAGED_PACKETS: usize = 100;
const SAMPLE_RATES: std::ops::RangeInclusive<u32> = 4_000..=768_000;

pub enum Error {
    /// The audio can't be converted.
    Unsupported(String),
    /// The source couldn't be read.
    Read(String),
}

enum Decoder {
    Opus(opus::Decoder),
    Other(Box<dyn AudioDecoder>),
}

pub struct Transcoder {
    source: Option<Box<dyn MediaSource>>,
    format: Option<Box<dyn FormatReader>>,
    track: u32,
    decoder: Option<Decoder>,
    resampler: Option<Resampler>,
    encoder: opus::Encoder,
    channels: usize,

    /// Decoded samples, as they come out of the decoder.
    decoded: Vec<f32>,
    /// Decoded samples, as stereo.
    stereo: Vec<f32>,
    /// Samples at 48 kHz that are ready to be encoded.
    ready: Vec<f32>,

    damaged: usize,
    encoded: bool,
    finished: bool,
}

impl Transcoder {
    pub fn new(source: Box<dyn MediaSource>, bitrate: i32, channels: usize) -> Result<Self, String> {
        Ok(Self {
            source: Some(source),
            format: None,
            track: 0,
            decoder: None,
            resampler: None,
            encoder: opus::Encoder::new(bitrate, channels)?,
            channels,
            decoded: Vec::new(),
            stereo: Vec::new(),
            ready: Vec::new(),
            damaged: 0,
            encoded: false,
            finished: false,
        })
    }

    /// Get up to `count` more packets. Fewer means that the audio has ended.
    pub fn read(&mut self, count: usize, volume: impl Fn() -> f32) -> Result<Vec<Vec<u8>>, Error> {
        let mut packets = Vec::with_capacity(count.min(1_000));

        while packets.len() < count {
            if self.encode(&mut packets, count)? {
                continue;
            }

            if self.finished {
                break;
            }

            if let Err(error) = self.decode(volume()) {
                self.finished = true;
                self.ready.clear();
                return Err(error);
            }
        }

        Ok(packets)
    }

    /// Encode the samples that are ready. Returns `false` if there weren't enough for a packet.
    fn encode(&mut self, packets: &mut Vec<Vec<u8>>, count: usize) -> Result<bool, Error> {
        let size = FRAME_SAMPLES * 2;

        if self.finished && !self.ready.is_empty() {
            self.ready.resize(self.ready.len().next_multiple_of(size), 0.0);
        }

        let frames = (self.ready.len() / size).min(count - packets.len());

        for frame in self.ready[..frames * size].chunks_exact(size) {
            let packet = if self.channels == 2 {
                self.encoder.encode(frame)
            } else {
                let mono: Vec<f32> = frame.chunks_exact(2).map(|pair| (pair[0] + pair[1]) / 2.0).collect();
                self.encoder.encode(&mono)
            };

            packets.push(packet.map_err(Error::Unsupported)?);
        }

        self.ready.drain(..frames * size);
        self.encoded |= frames > 0;
        Ok(frames > 0)
    }

    /// Decode one more packet of the source.
    fn decode(&mut self, volume: f32) -> Result<(), Error> {
        if let Some(source) = self.source.take() {
            self.open(source)?;
        }

        let Some(format) = self.format.as_mut() else { return Ok(()) };

        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => return self.finish(),
            Err(MediaError::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                return self.finish();
            }
            Err(MediaError::IoError(error)) => return Err(Error::Read(error.to_string())),
            // Radio stations start a new stream for each song
            Err(MediaError::ResetRequired) => return self.select_track(),
            Err(MediaError::DecodeError(error)) => return self.skip_damaged(error),
            Err(error) => return Err(Error::Unsupported(error.to_string())),
        };

        if packet.track_id != self.track {
            return Ok(());
        }

        let rate = match self.decoder.as_mut() {
            Some(Decoder::Opus(decoder)) => {
                if !decoder.decode(&packet.data, &mut self.stereo) {
                    return self.skip_damaged("Damaged Opus packet");
                }

                SAMPLE_RATE
            }
            Some(Decoder::Other(decoder)) => match decoder.decode(&packet) {
                Ok(audio) => {
                    self.decoded.resize(audio.samples_interleaved(), 0.0);
                    audio.copy_to_slice_interleaved(&mut self.decoded);
                    mix_to_stereo(&self.decoded, audio.spec().channels(), &mut self.stereo);
                    audio.spec().rate()
                }
                Err(MediaError::DecodeError(error)) => return self.skip_damaged(error),
                Err(MediaError::IoError(_)) => return self.skip_damaged("Incomplete packet"),
                Err(MediaError::ResetRequired) => return self.select_track(),
                Err(error) => return Err(Error::Unsupported(error.to_string())),
            },
            None => return Ok(()),
        };

        self.damaged = 0;
        let start = self.ready.len();

        if rate == SAMPLE_RATE {
            self.ready.extend_from_slice(&self.stereo);
        } else if !SAMPLE_RATES.contains(&rate) {
            return Err(Error::Unsupported(format!("Sample rate of {rate} Hz isn't supported")));
        } else {
            if self.resampler.as_ref().is_none_or(|resampler| resampler.rate != rate) {
                self.resampler = Some(Resampler::new(rate));
            }

            if let Some(resampler) = self.resampler.as_mut() {
                resampler.process(&self.stereo, &mut self.ready);
            }
        }

        for sample in &mut self.ready[start..] {
            *sample = (*sample * volume).clamp(-1.0, 1.0);
        }

        Ok(())
    }

    fn finish(&mut self) -> Result<(), Error> {
        self.finished = true;

        if self.encoded || !self.ready.is_empty() {
            return Ok(());
        }

        Err(Error::Unsupported("No audio found".into()))
    }

    fn open(&mut self, source: Box<dyn MediaSource>) -> Result<(), Error> {
        let stream = MediaSourceStream::new(source, Default::default());

        let format = symphonia::default::get_probe()
            .probe(&Hint::new(), stream, FormatOptions::default(), MetadataOptions::default())
            .map_err(|error| Error::Unsupported(format!("Format not recognized: {error}")))?;

        self.format = Some(format);
        self.select_track()
    }

    fn select_track(&mut self) -> Result<(), Error> {
        let track = self.format.as_ref().and_then(|format| format.default_track(TrackType::Audio));

        let Some((track, parameters)) = track.and_then(|track| Some((track, track.codec_params.as_ref()?.audio()?)))
        else {
            return Err(Error::Unsupported("No audio track found".into()));
        };

        self.track = track.id;
        self.decoder = Some(if parameters.codec == CODEC_ID_OPUS {
            Decoder::Opus(opus::Decoder::new(parameters.extra_data.as_deref()).map_err(Error::Unsupported)?)
        } else {
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(parameters, &AudioDecoderOptions::default())
                .map_err(|error| Error::Unsupported(format!("Codec not supported: {error}")))?;

            Decoder::Other(decoder)
        });

        Ok(())
    }

    fn skip_damaged(&mut self, reason: &str) -> Result<(), Error> {
        self.damaged += 1;

        if self.damaged > MAX_DAMAGED_PACKETS {
            return Err(Error::Unsupported(format!("Too much damaged audio: {reason}")));
        }

        Ok(())
    }
}

/// How much of a channel goes to the left and right.
fn channel_gains(position: Position) -> (f32, f32) {
    const HALF_POWER: f32 = std::f32::consts::FRAC_1_SQRT_2;

    if position == Position::FRONT_LEFT {
        (1.0, 0.0)
    } else if position == Position::FRONT_RIGHT {
        (0.0, 1.0)
    } else if position == Position::REAR_LEFT || position == Position::SIDE_LEFT {
        (HALF_POWER, 0.0)
    } else if position == Position::REAR_RIGHT || position == Position::SIDE_RIGHT {
        (0.0, HALF_POWER)
    } else if position == Position::LFE1 {
        (0.0, 0.0)
    } else {
        (HALF_POWER, HALF_POWER)
    }
}

/// Replace `output` with a stereo version of interleaved samples.
fn mix_to_stereo(samples: &[f32], channels: &Channels, output: &mut Vec<f32>) {
    output.clear();

    match channels.count() {
        0 => {}
        1 => output.extend(samples.iter().flat_map(|sample| [*sample, *sample])),
        2 => output.extend_from_slice(samples),
        count => {
            let mut gains: Vec<(f32, f32)> = match channels {
                Channels::Positioned(positions) => positions.iter().map(channel_gains).collect(),
                _ => vec![(1.0, 0.0), (0.0, 1.0)],
            };
            gains.resize(count, (0.0, 0.0));

            let left: f32 = gains.iter().map(|gain| gain.0).sum();
            let right: f32 = gains.iter().map(|gain| gain.1).sum();
            let loudest = left.max(right).max(1.0);

            for frame in samples.chunks_exact(count) {
                let (left, right) = frame
                    .iter()
                    .zip(&gains)
                    .fold((0.0, 0.0), |sum, (sample, gain)| (sum.0 + sample * gain.0, sum.1 + sample * gain.1));
                output.extend([left / loudest, right / loudest]);
            }
        }
    }
}
