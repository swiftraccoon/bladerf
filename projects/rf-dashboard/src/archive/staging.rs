//! Open a bounded gzip file on the first decoded observation.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use flate2::{Compression, write::GzEncoder};

pub(super) struct Staging<'a> {
    path: &'a Path,
    budget: u64,
    stream: Option<BufWriter<GzEncoder<Limited>>>,
}

impl<'a> Staging<'a> {
    pub(super) fn new(path: &'a Path, budget: u64) -> Self {
        Self {
            path,
            budget,
            stream: None,
        }
    }

    pub(super) fn finish(self) -> io::Result<Option<File>> {
        self.stream
            .map(|stream| {
                let encoder = stream
                    .into_inner()
                    .map_err(io::IntoInnerError::into_error)?;
                Ok(encoder.finish()?.file)
            })
            .transpose()
    }
}

impl Write for Staging<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let stream = match &mut self.stream {
            Some(stream) => stream,
            slot @ None => {
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(self.path)?;
                let writer = Limited {
                    file,
                    remaining: self.budget,
                };
                slot.insert(BufWriter::new(GzEncoder::new(writer, Compression::fast())))
            }
        };
        stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.as_mut().map_or(Ok(()), Write::flush)
    }
}

struct Limited {
    file: File,
    remaining: u64,
}

impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::other(
                "compressed visit exceeds archive staging budget; keep its decoded sources for offline export",
            ));
        }
        let written = self.file.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
