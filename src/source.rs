//! Lets Symphonia read audio from a Python object.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

use pyo3::prelude::*;
use pyo3::types::PyBytes;
use symphonia::core::io::MediaSource;

/// The error raised by the Python object, since Symphonia doesn't always pass it on.
#[derive(Clone, Default)]
pub struct SourceError(Arc<Mutex<Option<PyErr>>>);

impl SourceError {
    pub fn take(&self) -> Option<PyErr> {
        self.0.lock().unwrap_or_else(|error| error.into_inner()).take()
    }

    fn store(&self, error: PyErr) -> io::Error {
        let message = error.to_string();
        *self.0.lock().unwrap_or_else(|error| error.into_inner()) = Some(error);
        io::Error::other(message)
    }
}

/// A Python object with a `read` method, like a file. If it's `seekable`, it also needs `seek`.
pub struct PySource {
    object: Py<PyAny>,
    size: Option<u64>,
    error: SourceError,
}

impl PySource {
    pub fn new(object: &Bound<'_, PyAny>, error: SourceError) -> PyResult<Self> {
        let seekable = object.hasattr("seekable")? && object.call_method0("seekable")?.is_truthy()?;

        let size = if seekable {
            let start: u64 = object.call_method1("seek", (0, 1))?.extract()?;
            let size: u64 = object.call_method1("seek", (0, 2))?.extract()?;
            object.call_method1("seek", (start, 0))?;
            Some(size)
        } else {
            None
        };

        Ok(Self { object: object.clone().unbind(), size, error })
    }
}

impl Read for PySource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        Python::attach(|py| {
            let mut read = || -> PyResult<usize> {
                let data = self.object.bind(py).call_method1("read", (buffer.len(),))?;
                let data = data.cast::<PyBytes>()?.as_bytes();

                if data.len() > buffer.len() {
                    return Err(pyo3::exceptions::PyValueError::new_err("`read` returned more than it was asked for"));
                }

                buffer[..data.len()].copy_from_slice(data);
                Ok(data.len())
            };

            read().map_err(|error| self.error.store(error))
        })
    }
}

impl Seek for PySource {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let (offset, whence) = match position {
            SeekFrom::Start(offset) => (i64::try_from(offset).map_err(io::Error::other)?, 0),
            SeekFrom::Current(offset) => (offset, 1),
            SeekFrom::End(offset) => (offset, 2),
        };

        Python::attach(|py| {
            self.object
                .bind(py)
                .call_method1("seek", (offset, whence))
                .and_then(|position| position.extract())
                .map_err(|error| self.error.store(error))
        })
    }
}

impl MediaSource for PySource {
    fn is_seekable(&self) -> bool {
        self.size.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.size
    }
}
