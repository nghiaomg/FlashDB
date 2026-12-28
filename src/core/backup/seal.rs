//! The file format of a local backup: the bytes are cut into frames of
//! [`FRAME`] bytes, each compressed on its own and sealed with AES-256-GCM.
//! Only one frame is held in memory at a time, so a backup of any size takes
//! the same room.
//!
//! A file is `magic (8) | file id (16)`, then the frames. A frame is
//! `length (u32 LE) | last (u8) | nonce (12) | sealed data`. The index of the
//! frame, its `last` flag and the file id are authenticated, so a frame that
//! is moved, dropped, cut short or taken from another file is refused when it
//! is read, and bytes after the last frame are refused too.

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 8] = b"FLDBBK02";
/// Plain bytes per frame.
pub const FRAME: usize = 1 << 20;
const NONCE: usize = 12;
/// The random id that every file starts with.
const ID: usize = 16;
/// A frame larger than this is taken as a damaged file, not read.
const LIMIT: usize = 64 << 20;

fn key_for(key: &[u8; 32]) -> Result<LessSafeKey, String> {
    UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| "The backup key is not usable".to_string())
}

fn aad(index: u64, last: bool, id: &[u8; ID]) -> [u8; 9 + ID] {
    let mut out = [0u8; 9 + ID];
    out[..8].copy_from_slice(&index.to_le_bytes());
    out[8] = u8::from(last);
    out[9..].copy_from_slice(id);
    out
}

/// Writes the frames. `finish` must be called, or the file has no last frame
/// and cannot be read back.
pub struct Sealer<W: Write> {
    out: W,
    key: LessSafeKey,
    id: [u8; ID],
    plain: Vec<u8>,
    index: u64,
}

impl<W: Write> Sealer<W> {
    pub fn new(mut out: W, key: &[u8; 32]) -> Result<Sealer<W>, String> {
        // A random id per file: frames cannot be spliced in from another backup.
        let mut id = [0u8; ID];
        SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| "No random numbers".to_string())?;
        out.write_all(MAGIC).map_err(|error| error.to_string())?;
        out.write_all(&id).map_err(|error| error.to_string())?;
        Ok(Sealer {
            out,
            key: key_for(key)?,
            id,
            plain: Vec::with_capacity(FRAME),
            index: 0,
        })
    }

    fn frame(&mut self, last: bool) -> io::Result<()> {
        let mut packed = Vec::new();
        {
            let mut encoder = DeflateEncoder::new(&mut packed, Compression::fast());
            encoder.write_all(&self.plain)?;
            encoder.finish()?;
        }
        let mut nonce = [0u8; NONCE];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| io::Error::other("no random numbers"))?;
        let header = aad(self.index, last, &self.id);
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&header[..]),
                &mut packed,
            )
            .map_err(|_| io::Error::other("sealing failed"))?;
        let length = (packed.len() + NONCE + 1) as u32;
        self.out.write_all(&length.to_le_bytes())?;
        self.out.write_all(&[u8::from(last)])?;
        self.out.write_all(&nonce)?;
        self.out.write_all(&packed)?;
        self.plain.clear();
        self.index += 1;
        Ok(())
    }

    /// Writes the last frame and flushes. Gives back the file.
    pub fn finish(mut self) -> io::Result<W> {
        self.frame(true)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

impl<W: Write> Write for Sealer<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut rest = buf;
        while !rest.is_empty() {
            let take = (FRAME - self.plain.len()).min(rest.len());
            self.plain.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
            if self.plain.len() == FRAME {
                self.frame(false)?;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Reads the plain bytes back, checking every frame on the way.
pub struct Opener<R: Read> {
    input: R,
    key: LessSafeKey,
    id: [u8; ID],
    index: u64,
    current: Vec<u8>,
    position: usize,
    done: bool,
}

impl<R: Read> Opener<R> {
    pub fn new(mut input: R, key: &[u8; 32]) -> Result<Opener<R>, String> {
        let mut magic = [0u8; 8];
        input
            .read_exact(&mut magic)
            .map_err(|_| "The backup file is empty or cut short".to_string())?;
        if &magic != MAGIC {
            return Err("This file is not a FlashDB backup".to_string());
        }
        let mut id = [0u8; ID];
        input
            .read_exact(&mut id)
            .map_err(|_| "The backup file is empty or cut short".to_string())?;
        Ok(Opener {
            input,
            key: key_for(key)?,
            id,
            index: 0,
            current: Vec::new(),
            position: 0,
            done: false,
        })
    }

    fn next_frame(&mut self) -> io::Result<()> {
        let mut length = [0u8; 4];
        self.input.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        if !(1 + NONCE + 16..=LIMIT).contains(&length) {
            return Err(io::Error::other("The backup is damaged"));
        }
        let mut body = vec![0u8; length];
        self.input.read_exact(&mut body)?;
        let last = match body[0] {
            0 => false,
            1 => true,
            _ => return Err(io::Error::other("The backup is damaged")),
        };
        let mut nonce = [0u8; NONCE];
        nonce.copy_from_slice(&body[1..1 + NONCE]);
        let header = aad(self.index, last, &self.id);
        let sealed = &mut body[1 + NONCE..];
        let opened = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&header[..]),
                sealed,
            )
            .map_err(|_| io::Error::other("The backup key does not open this file"))?;
        let mut plain = Vec::new();
        DeflateDecoder::new(&opened[..]).read_to_end(&mut plain)?;
        self.current = plain;
        self.position = 0;
        self.index += 1;
        self.done = last;
        if last {
            // Nothing may follow the last frame.
            let mut probe = [0u8; 1];
            if self.input.read(&mut probe)? != 0 {
                return Err(io::Error::other("The backup is damaged"));
            }
        }
        Ok(())
    }
}

impl<R: Read> Read for Opener<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.position < self.current.len() {
                let count = buf.len().min(self.current.len() - self.position);
                buf[..count].copy_from_slice(&self.current[self.position..self.position + count]);
                self.position += count;
                return Ok(count);
            }
            if self.done {
                return Ok(0);
            }
            // A file that ends before its last frame was cut short.
            self.next_frame().map_err(|error| match error.kind() {
                io::ErrorKind::UnexpectedEof => io::Error::other("The backup is cut short"),
                _ => error,
            })?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    const KEY: [u8; 32] = [7; 32];
    /// Where the frames start: the magic and the file id.
    const HEADER: usize = MAGIC.len() + ID;

    fn seal(data: &[u8]) -> Vec<u8> {
        let mut sealer = Sealer::new(Vec::new(), &KEY).unwrap();
        sealer.write_all(data).unwrap();
        sealer.finish().unwrap()
    }

    fn open(file: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut opener = Opener::new(file, key)?;
        opener
            .read_to_end(&mut out)
            .map_err(|error| error.to_string())?;
        Ok(out)
    }

    #[test]
    fn round_trips_small_and_empty_input() {
        assert_eq!(open(&seal(b"hello rows\n"), &KEY).unwrap(), b"hello rows\n");
        assert_eq!(open(&seal(b""), &KEY).unwrap(), b"");
    }

    #[test]
    fn round_trips_across_many_frames() {
        let data: Vec<u8> = (0..(FRAME * 3 + 1234)).map(|i| (i % 251) as u8).collect();
        assert_eq!(open(&seal(&data), &KEY).unwrap(), data);
    }

    #[test]
    fn compresses_repetitive_rows() {
        let line = b"{\"id\":12345,\"status\":\"shipped\",\"total\":99.5}\n";
        let data: Vec<u8> = line
            .iter()
            .cycle()
            .take(line.len() * 200_000)
            .copied()
            .collect();
        let file = seal(&data);
        assert!(
            file.len() * 20 < data.len(),
            "{} vs {}",
            file.len(),
            data.len()
        );
        assert_eq!(open(&file, &KEY).unwrap(), data);
    }

    #[test]
    fn a_wrong_key_is_refused() {
        assert!(open(&seal(b"secret"), &[8; 32]).is_err());
    }

    #[test]
    fn a_changed_byte_is_refused() {
        let mut file = seal(b"row one\nrow two\n");
        let last = file.len() - 1;
        file[last] ^= 1;
        assert!(open(&file, &KEY).is_err());
    }

    #[test]
    fn a_cut_short_file_is_refused() {
        let file = seal(&vec![9u8; FRAME * 2]);
        let cut = &file[..file.len() - 100];
        let error = open(cut, &KEY).unwrap_err();
        assert!(
            error.contains("damaged") || error.contains("cut short"),
            "{error}"
        );
    }

    /// The frames of a file, each with its length prefix.
    fn frames(file: &[u8]) -> Vec<&[u8]> {
        let mut out = Vec::new();
        let mut at = HEADER;
        while at < file.len() {
            let length = u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
            out.push(&file[at..at + 4 + length]);
            at += 4 + length;
        }
        out
    }

    #[test]
    fn frames_in_the_wrong_order_are_refused() {
        let file = seal(&vec![3u8; FRAME * 2 + 10]);
        let parts = frames(&file);
        assert_eq!(parts.len(), 3);
        let mut swapped = file[..HEADER].to_vec();
        for part in [parts[1], parts[0], parts[2]] {
            swapped.extend_from_slice(part);
        }
        assert!(open(&swapped, &KEY).is_err());
    }

    #[test]
    fn a_frame_dropped_from_the_middle_is_refused() {
        let file = seal(&vec![4u8; FRAME * 2 + 10]);
        let parts = frames(&file);
        let mut dropped = file[..HEADER].to_vec();
        for part in [parts[0], parts[2]] {
            dropped.extend_from_slice(part);
        }
        assert!(open(&dropped, &KEY).is_err());
    }

    #[test]
    fn bytes_after_the_last_frame_are_refused() {
        let mut file = seal(b"a\nb\n");
        file.push(0);
        assert!(open(&file, &KEY).is_err());
    }

    #[test]
    fn frames_cannot_be_spliced_between_backups() {
        let first = seal(&vec![5u8; FRAME + 10]);
        let second = seal(&vec![5u8; FRAME + 10]);
        let mut spliced = second[..HEADER].to_vec();
        for part in frames(&first) {
            spliced.extend_from_slice(part);
        }
        assert!(open(&spliced, &KEY).is_err());
    }

    #[test]
    fn reads_line_by_line() {
        let file = seal(b"a\nb\nc\n");
        let lines: Vec<String> = BufReader::new(Opener::new(&file[..], &KEY).unwrap())
            .lines()
            .map(|line| line.unwrap())
            .collect();
        assert_eq!(lines, ["a", "b", "c"]);
    }
}
