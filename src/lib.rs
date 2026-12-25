//! Converts audio into Opus packets that Discord can play.

mod opus;
mod resample;
mod source;
mod transcode;
mod volume;

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyOSError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use source::{PySource, SourceError};
use transcode::{Error, Transcoder};

create_exception!(hikariwave_codec, UnsupportedAudioError, PyException, "Raised when audio can't be converted.");

/// Converts audio into Opus packets, each containing 20 milliseconds of audio.
#[pyclass(frozen, module = "hikariwave_codec")]
struct Encoder {
    transcoder: Mutex<Transcoder>,
    error: SourceError,
    volume: AtomicU32,
}

/// Changes the volume of Opus packets, each containing 20 milliseconds of audio.
#[pyclass(frozen, module = "hikariwave_codec")]
struct VolumeFilter {
    filter: Mutex<volume::VolumeFilter>,
    volume: AtomicU32,
}

fn check_settings(bitrate: i32, channels: usize) -> PyResult<()> {
    if !(6_000..=510_000).contains(&bitrate) {
        return Err(PyValueError::new_err("`bitrate` must be between 6000 and 510000"));
    }

    if !(1..=2).contains(&channels) {
        return Err(PyValueError::new_err("`channels` must be 1 or 2"));
    }

    Ok(())
}

fn check_volume(volume: f32) -> PyResult<u32> {
    if !volume.is_finite() || volume < 0.0 {
        return Err(PyValueError::new_err("`volume` must be a positive number"));
    }

    Ok(volume.to_bits())
}

#[pymethods]
impl Encoder {
    #[new]
    #[pyo3(signature = (source, *, bitrate=96_000, channels=2, volume=1.0))]
    fn new(source: &Bound<'_, PyAny>, bitrate: i32, channels: usize, volume: f32) -> PyResult<Self> {
        check_settings(bitrate, channels)?;

        let volume = AtomicU32::new(check_volume(volume)?);
        let error = SourceError::default();
        let source = PySource::new(source, error.clone())?;
        let transcoder = Transcoder::new(Box::new(source), bitrate, channels).map_err(PyOSError::new_err)?;

        Ok(Self { transcoder: Mutex::new(transcoder), error, volume })
    }

    #[getter]
    fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    #[setter]
    fn set_volume(&self, volume: f32) -> PyResult<()> {
        self.volume.store(check_volume(volume)?, Ordering::Relaxed);
        Ok(())
    }

    #[pyo3(signature = (count=50))]
    fn read<'py>(&self, py: Python<'py>, count: usize) -> PyResult<Vec<Bound<'py, PyBytes>>> {
        // Other Python threads can run in the meantime
        let result = py.detach(|| {
            let mut transcoder = self.transcoder.lock().unwrap_or_else(|error| error.into_inner());
            transcoder.read(count, || self.volume())
        });

        if let Some(error) = self.error.take() {
            return Err(error);
        }

        match result {
            Ok(packets) => Ok(packets.iter().map(|packet| PyBytes::new(py, packet)).collect()),
            Err(Error::Unsupported(message)) => Err(UnsupportedAudioError::new_err(message)),
            Err(Error::Read(message)) => Err(PyOSError::new_err(message)),
        }
    }
}

#[pymethods]
impl VolumeFilter {
    #[new]
    #[pyo3(signature = (*, bitrate=96_000, channels=2, volume=1.0))]
    fn new(bitrate: i32, channels: usize, volume: f32) -> PyResult<Self> {
        check_settings(bitrate, channels)?;

        let volume = AtomicU32::new(check_volume(volume)?);
        let filter = volume::VolumeFilter::new(bitrate, channels).map_err(PyOSError::new_err)?;

        Ok(Self { filter: Mutex::new(filter), volume })
    }

    #[getter]
    fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    #[setter]
    fn set_volume(&self, volume: f32) -> PyResult<()> {
        self.volume.store(check_volume(volume)?, Ordering::Relaxed);
        Ok(())
    }

    fn process<'py>(&self, py: Python<'py>, packet: &[u8]) -> PyResult<Bound<'py, PyBytes>> {
        let result = py.detach(|| {
            let mut filter = self.filter.lock().unwrap_or_else(|error| error.into_inner());
            filter.process(packet, self.volume())
        });

        result.map(|packet| PyBytes::new(py, &packet)).map_err(UnsupportedAudioError::new_err)
    }
}

#[pymodule(gil_used = false)]
fn hikariwave_codec(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    module.add("UnsupportedAudioError", module.py().get_type::<UnsupportedAudioError>())?;
    module.add_class::<Encoder>()?;
    module.add_class::<VolumeFilter>()
}
