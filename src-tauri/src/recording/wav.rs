//! Minimal 16-bit PCM WAV writer for recording chunks, and header repair for
//! chunks left open by a crash. Chunks are a few hundred MB at most, so the
//! 32-bit RIFF sizes are enough.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const HEADER_LEN: u64 = 44;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
}

fn header(sample_rate: u32, channels: u16, data_bytes: u32) -> [u8; 44] {
    let block_align = channels * 2;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    h[28..32].copy_from_slice(&(sample_rate * block_align as u32).to_le_bytes());
    h[32..34].copy_from_slice(&block_align.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

pub struct WavWriter {
    out: BufWriter<File>,
    sample_rate: u32,
    channels: u16,
    data_bytes: u64,
    scratch: Vec<u8>,
}

impl WavWriter {
    pub fn create(path: &Path, sample_rate: u32, channels: u16) -> io::Result<Self> {
        let mut out = BufWriter::with_capacity(256 * 1024, File::create(path)?);
        // Sizes stay 0 until finish(); repair() recomputes them after a crash.
        out.write_all(&header(sample_rate, channels, 0))?;
        Ok(Self { out, sample_rate, channels, data_bytes: 0, scratch: Vec::new() })
    }

    pub fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        self.scratch.clear();
        self.scratch.reserve(samples.len() * 2);
        for s in samples {
            self.scratch.extend_from_slice(&s.to_le_bytes());
        }
        self.out.write_all(&self.scratch)?;
        self.data_bytes += self.scratch.len() as u64;
        Ok(())
    }

    pub fn frames(&self) -> u64 {
        self.data_bytes / (self.channels as u64 * 2)
    }

    /// Hand buffered data to the OS (survives a process crash).
    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }

    /// Flush and force the data to disk (survives a power cut).
    pub fn sync(&mut self) -> io::Result<()> {
        self.out.flush()?;
        self.out.get_ref().sync_data()
    }

    /// Write the final sizes into the header. Returns the frame count.
    pub fn finish(mut self) -> io::Result<u64> {
        self.out.flush()?;
        let frames = self.frames();
        let mut f = self.out.into_inner().map_err(|e| e.into_error())?;
        let data = u32::try_from(self.data_bytes).map_err(|_| io::Error::other("WAV chunk over 4 GB"))?;
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&header(self.sample_rate, self.channels, data))?;
        f.sync_all()?;
        Ok(frames)
    }
}

/// Read the format of a chunk written by [`WavWriter`] and its frame count
/// as implied by the file length (the header sizes may be stale).
pub fn inspect(path: &Path) -> io::Result<WavInfo> {
    let mut f = File::open(path)?;
    let mut h = [0u8; 44];
    f.read_exact(&mut h)?;
    if &h[0..4] != b"RIFF" || &h[8..12] != b"WAVE" || &h[12..16] != b"fmt " || &h[36..40] != b"data" {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a recording chunk"));
    }
    let format = u16::from_le_bytes([h[20], h[21]]);
    let channels = u16::from_le_bytes([h[22], h[23]]);
    let sample_rate = u32::from_le_bytes([h[24], h[25], h[26], h[27]]);
    let bits = u16::from_le_bytes([h[34], h[35]]);
    if format != 1 || bits != 16 || channels == 0 || sample_rate == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "unexpected chunk format"));
    }
    let len = f.metadata()?.len();
    let frames = len.saturating_sub(HEADER_LEN) / (channels as u64 * 2);
    Ok(WavInfo { sample_rate, channels, frames })
}

/// Make a chunk left open by a crash playable: drop a trailing partial frame
/// and rewrite the header sizes from the file length.
pub fn repair(path: &Path) -> io::Result<WavInfo> {
    let info = inspect(path)?;
    let data = info.frames * info.channels as u64 * 2;
    let data32 = u32::try_from(data).map_err(|_| io::Error::other("WAV chunk over 4 GB"))?;
    let mut f = OpenOptions::new().write(true).open(path)?;
    f.set_len(HEADER_LEN + data)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&header(info.sample_rate, info.channels, data32))?;
    f.sync_all()?;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header_sizes(path: &Path) -> (u32, u32) {
        let b = std::fs::read(path).unwrap();
        (u32::from_le_bytes(b[4..8].try_into().unwrap()), u32::from_le_bytes(b[40..44].try_into().unwrap()))
    }

    #[test]
    fn finish_writes_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, 48_000, 2).unwrap();
        w.write(&[1, -1, 2, -2, 3, -3]).unwrap();
        assert_eq!(w.finish().unwrap(), 3);
        assert_eq!(header_sizes(&p), (36 + 12, 12));
        assert_eq!(inspect(&p).unwrap(), WavInfo { sample_rate: 48_000, channels: 2, frames: 3 });
    }

    #[test]
    fn repair_fixes_an_unfinished_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        let mut w = WavWriter::create(&p, 16_000, 2).unwrap();
        w.write(&[7; 10]).unwrap();
        w.flush().unwrap();
        drop(w); // a crash: sizes never written
        // A torn final frame (one stray byte).
        OpenOptions::new().append(true).open(&p).unwrap().write_all(&[9]).unwrap();
        assert_eq!(header_sizes(&p), (36, 0));

        let info = repair(&p).unwrap();
        assert_eq!(info.frames, 5);
        assert_eq!(header_sizes(&p), (36 + 20, 20));
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 44 + 20);
    }

    #[test]
    fn rejects_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.wav");
        std::fs::write(&p, [0u8; 64]).unwrap();
        assert!(inspect(&p).is_err());
    }
}
