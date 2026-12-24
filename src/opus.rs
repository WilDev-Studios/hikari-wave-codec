//! Safe wrappers around the parts of libopus that are needed.

use std::os::raw::c_int;
use std::ptr::NonNull;

use opusic_sys as sys;

/// Discord plays audio at 48 kHz, in packets of 20 milliseconds.
pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_SAMPLES: usize = 960;

/// The most samples that one Opus packet can contain (120 milliseconds).
const MAX_PACKET_SAMPLES: usize = 5_760;
const MAX_PACKET_SIZE: usize = 1_500;

pub struct Encoder {
    raw: NonNull<sys::OpusEncoder>,
    channels: usize,
}

// SAFETY: An encoder has no ties to the thread that created it, and it's only used through `&mut self`.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(bitrate: i32, channels: usize) -> Result<Self, String> {
        let mut error: c_int = 0;

        // SAFETY: All arguments are plain values, and `error` outlives the call.
        let raw = unsafe {
            sys::opus_encoder_create(SAMPLE_RATE as i32, channels as c_int, sys::OPUS_APPLICATION_AUDIO, &mut error)
        };
        let raw = NonNull::new(raw).ok_or_else(|| format!("Opus encoder couldn't start ({error})"))?;
        let encoder = Self { raw, channels };

        for (setting, value) in [
            (sys::OPUS_SET_BITRATE_REQUEST, bitrate),
            (sys::OPUS_SET_COMPLEXITY_REQUEST, 10),
            (sys::OPUS_SET_VBR_REQUEST, 1),
            (sys::OPUS_SET_VBR_CONSTRAINT_REQUEST, 0),
        ] {
            // SAFETY: The encoder is valid, and all of these settings take one integer.
            let result = unsafe { sys::opus_encoder_ctl(encoder.raw.as_ptr(), setting, value) };

            if result != 0 {
                return Err(format!("Opus encoder setting {setting} failed ({result})"));
            }
        }

        Ok(encoder)
    }

    /// Encode exactly `FRAME_SAMPLES` interleaved samples per channel.
    pub fn encode(&mut self, samples: &[f32]) -> Result<Vec<u8>, String> {
        assert_eq!(samples.len(), FRAME_SAMPLES * self.channels);

        let mut packet = vec![0; MAX_PACKET_SIZE];

        // SAFETY: The length of `samples` was checked, and libopus writes at most `packet.len()` bytes.
        let size = unsafe {
            sys::opus_encode_float(
                self.raw.as_ptr(),
                samples.as_ptr(),
                FRAME_SAMPLES as c_int,
                packet.as_mut_ptr(),
                packet.len() as i32,
            )
        };

        let size = usize::try_from(size).map_err(|_| format!("Opus encoding failed ({size})"))?;
        packet.truncate(size);
        Ok(packet)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: The encoder is valid and never used again.
        unsafe { sys::opus_encoder_destroy(self.raw.as_ptr()) }
    }
}

/// Decodes to 48 kHz stereo, whatever the original was.
pub struct Decoder {
    raw: NonNull<sys::OpusDecoder>,
}

// SAFETY: Same as for `Encoder`.
unsafe impl Send for Decoder {}

impl Decoder {
    /// Create a decoder from the `OpusHead` header, if the stream has one.
    pub fn new(head: Option<&[u8]>) -> Result<Self, String> {
        let head = head.filter(|head| head.len() >= 19 && head.starts_with(b"OpusHead"));

        if head.is_some_and(|head| head[18] != 0) {
            return Err("Surround Opus isn't supported".into());
        }

        let mut error: c_int = 0;

        // SAFETY: All arguments are plain values, and `error` outlives the call.
        let raw = unsafe { sys::opus_decoder_create(SAMPLE_RATE as i32, 2, &mut error) };
        let raw = NonNull::new(raw).ok_or_else(|| format!("Opus decoder couldn't start ({error})"))?;
        let decoder = Self { raw };

        if let Some(head) = head {
            let gain = i32::from(i16::from_le_bytes([head[16], head[17]]));

            // SAFETY: The decoder is valid, and this setting takes one integer.
            unsafe { sys::opus_decoder_ctl(decoder.raw.as_ptr(), sys::OPUS_SET_GAIN_REQUEST, gain) };
        }

        Ok(decoder)
    }

    /// Replace `output` with the interleaved samples of a packet. Returns `false` if the packet is damaged.
    pub fn decode(&mut self, packet: &[u8], output: &mut Vec<f32>) -> bool {
        output.clear();

        if packet.is_empty() {
            return false;
        }

        output.resize(MAX_PACKET_SAMPLES * 2, 0.0);

        // SAFETY: `output` has space for the most samples that libopus is allowed to write.
        let samples = unsafe {
            sys::opus_decode_float(
                self.raw.as_ptr(),
                packet.as_ptr(),
                packet.len() as i32,
                output.as_mut_ptr(),
                MAX_PACKET_SAMPLES as c_int,
                0,
            )
        };

        output.truncate(usize::try_from(samples).unwrap_or(0) * 2);
        samples > 0
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: The decoder is valid and never used again.
        unsafe { sys::opus_decoder_destroy(self.raw.as_ptr()) }
    }
}
