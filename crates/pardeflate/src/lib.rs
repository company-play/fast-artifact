//! DEFLATE compression of one stream in independent chunks.
//!
//! [`Compressor::chunk`] compresses one chunk. The outputs of a stream's chunks, joined in
//! order, are one ordinary raw DEFLATE stream that any inflater reads, when exactly the last
//! chunk is compressed as [`Place::Last`]. Chunks share no history, so each can be compressed
//! on its own thread.
//!
//! [`Decompressor::inflate`] inflates a whole stream in one call; [`Inflater`] inflates one
//! stream piece by piece, as its bytes arrive.

use std::ffi::c_void;
use std::ptr::NonNull;

use libdeflate_chunk_sys as sys;

/// Bytes a chunk that is not the last can need past libdeflate's own bound.
const JOIN_BYTES: usize = 6;

/// Where a chunk stands in its stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// More chunks follow: the output marks no block final and ends on a byte boundary.
    More,
    /// The stream ends with this chunk.
    Last,
}

/// What can fail here.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The level is outside libdeflate's 0 to 12.
    #[error("compression level {0} is outside 0 to 12")]
    Level(u8),
    /// libdeflate could not allocate.
    #[error("libdeflate could not allocate a {0}")]
    Alloc(&'static str),
    /// A compressed stream did not inflate to the size its entry states.
    #[error("the data is not a DEFLATE stream of {expected} bytes")]
    Inflate {
        /// The size the caller expected.
        expected: usize,
    },
    /// A stream fed to an [`Inflater`] is not valid DEFLATE data.
    #[error("the data is not a valid DEFLATE stream")]
    Corrupt,
}

/// A libdeflate compressor of one level, for one thread.
pub struct Compressor {
    raw: NonNull<sys::Compressor>,
}

// SAFETY: a libdeflate compressor has no thread affinity; it only may not be used by two
// threads at once, which `&mut self` on every use guarantees.
unsafe impl Send for Compressor {}

impl Compressor {
    /// A compressor of `level`: 0 stores, 1 is fastest, 6 is zlib's default effort, 12 is smallest.
    pub fn new(level: u8) -> Result<Self, Error> {
        if level > 12 {
            return Err(Error::Level(level));
        }
        // SAFETY: the level is in libdeflate's range; a null answer is handled.
        let raw = unsafe { sys::libdeflate_alloc_compressor(i32::from(level)) };
        NonNull::new(raw).map(|raw| Self { raw }).ok_or(Error::Alloc("compressor"))
    }

    /// Appends the compressed form of `input` to `out`.
    pub fn chunk(&mut self, input: &[u8], place: Place, out: &mut Vec<u8>) {
        // SAFETY: `raw` is a live compressor.
        let bound = unsafe { sys::libdeflate_deflate_compress_bound(self.raw.as_ptr(), input.len()) } + JOIN_BYTES;
        out.reserve(bound);
        let spare = out.spare_capacity_mut();
        // SAFETY: `input` is readable for its length, `spare` is writable for its length, and
        // libdeflate writes at most the length it is given.
        let written = unsafe {
            sys::libdeflate_deflate_compress_chunk(
                self.raw.as_ptr(),
                input.as_ptr().cast::<c_void>(),
                input.len(),
                spare.as_mut_ptr().cast::<c_void>(),
                spare.len(),
                i32::from(place == Place::Last),
            )
        };
        assert!(written != 0, "libdeflate's bound of {bound} bytes did not hold {} input bytes", input.len());
        // SAFETY: libdeflate initialised `written` bytes of the spare capacity.
        unsafe { out.set_len(out.len() + written) };
    }
}

impl Drop for Compressor {
    fn drop(&mut self) {
        // SAFETY: `raw` came from libdeflate_alloc_compressor and is freed once.
        unsafe { sys::libdeflate_free_compressor(self.raw.as_ptr()) };
    }
}

/// A libdeflate decompressor, for one thread.
pub struct Decompressor {
    raw: NonNull<sys::Decompressor>,
}

// SAFETY: as for `Compressor`.
unsafe impl Send for Decompressor {}

impl Decompressor {
    /// A decompressor.
    pub fn new() -> Result<Self, Error> {
        // SAFETY: no arguments; a null answer is handled.
        let raw = unsafe { sys::libdeflate_alloc_decompressor() };
        NonNull::new(raw).map(|raw| Self { raw }).ok_or(Error::Alloc("decompressor"))
    }

    /// Inflates the whole raw DEFLATE stream `input`, which must hold exactly `out.len()` bytes.
    pub fn inflate(&mut self, input: &[u8], out: &mut [u8]) -> Result<(), Error> {
        let mut produced = 0usize;
        // SAFETY: both buffers are valid for their lengths; libdeflate writes within `out`.
        let code = unsafe {
            sys::libdeflate_deflate_decompress_ex(
                self.raw.as_ptr(),
                input.as_ptr().cast::<c_void>(),
                input.len(),
                out.as_mut_ptr().cast::<c_void>(),
                out.len(),
                std::ptr::null_mut(),
                &mut produced,
            )
        };
        if code == 0 && produced == out.len() { Ok(()) } else { Err(Error::Inflate { expected: out.len() }) }
    }
}

impl Drop for Decompressor {
    fn drop(&mut self) {
        // SAFETY: `raw` came from libdeflate_alloc_decompressor and is freed once.
        unsafe { sys::libdeflate_free_decompressor(self.raw.as_ptr()) };
    }
}

/// One raw DEFLATE stream inflated piece by piece, for a stream too large to hold whole.
///
/// It runs on zlib-rs: on 300 MB of `/usr` files compressed at level 6, fed in 4 MiB pieces
/// into a 1 MiB output buffer, zlib-rs inflated 910 MB/s and miniz_oxide 605 MB/s.
pub struct Inflater {
    raw: flate2::Decompress,
    ended: bool,
}

/// What one [`Inflater::inflate`] call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// Input bytes taken.
    pub read: usize,
    /// Output bytes written to the front of the output buffer.
    pub wrote: usize,
    /// The stream's final block has ended; later input is not DEFLATE data.
    pub ended: bool,
}

impl Default for Inflater {
    fn default() -> Self {
        Self::new()
    }
}

impl Inflater {
    /// An inflater at the start of a stream.
    #[must_use]
    pub fn new() -> Self {
        Self { raw: flate2::Decompress::new(false), ended: false }
    }

    /// Inflates from `input` into `out` until either runs out or the stream ends.
    pub fn inflate(&mut self, input: &[u8], out: &mut [u8]) -> Result<Step, Error> {
        if self.ended {
            return Ok(Step { read: 0, wrote: 0, ended: true });
        }
        let (read_before, wrote_before) = (self.raw.total_in(), self.raw.total_out());
        let status = self.raw.decompress(input, out, flate2::FlushDecompress::None).map_err(|_| Error::Corrupt)?;
        self.ended = status == flate2::Status::StreamEnd;
        let read = usize::try_from(self.raw.total_in() - read_before).map_err(|_| Error::Corrupt)?;
        let wrote = usize::try_from(self.raw.total_out() - wrote_before).map_err(|_| Error::Corrupt)?;
        Ok(Step { read, wrote, ended: self.ended })
    }

    /// Whether the stream's final block has ended.
    #[must_use]
    pub fn ended(&self) -> bool {
        self.ended
    }
}

/// The CRC-32 of `data` continued from `crc` (0 for a start).
#[must_use]
pub fn crc32(crc: u32, data: &[u8]) -> u32 {
    // SAFETY: `data` is readable for its length.
    unsafe { sys::libdeflate_crc32(crc, data.as_ptr().cast::<c_void>(), data.len()) }
}

/// The CRC-32 of two byte runs joined, from each run's CRC-32 and the second run's length.
#[must_use]
pub fn crc32_join(first: u32, second: u32, second_len: u64) -> u32 {
    // Multiplying by x^(8 * second_len) modulo the CRC polynomial moves `first` past the
    // second run; the operator is squared once per bit of the length (zlib's crc32_combine).
    fn times(matrix: &[u32; 32], mut vector: u32) -> u32 {
        let mut sum = 0;
        let mut row = 0;
        while vector != 0 {
            if vector & 1 != 0 {
                sum ^= matrix[row];
            }
            vector >>= 1;
            row += 1;
        }
        sum
    }
    fn square(matrix: &[u32; 32]) -> [u32; 32] {
        std::array::from_fn(|row| times(matrix, matrix[row]))
    }
    if second_len == 0 {
        return first;
    }
    // The operator for one zero bit.
    let mut odd = [0u32; 32];
    odd[0] = 0xEDB8_8320;
    for (row, slot) in odd.iter_mut().enumerate().skip(1) {
        *slot = 1 << (row - 1);
    }
    // Two zero bits, then four: the first squaring below then gives one zero byte.
    let mut even = square(&odd);
    odd = square(&even);
    let mut crc = first;
    let mut len = second_len;
    loop {
        even = square(&odd);
        if len & 1 != 0 {
            crc = times(&even, crc);
        }
        len >>= 1;
        if len == 0 {
            break;
        }
        odd = square(&even);
        if len & 1 != 0 {
            crc = times(&odd, crc);
        }
        len >>= 1;
        if len == 0 {
            break;
        }
    }
    crc ^ second
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::{Compressor, Decompressor, Inflater, Place, Step, crc32, crc32_join};

    /// Bytes with long and short repeats and some noise, so every block type appears.
    fn mixed(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed | 1;
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let run = (state % 97) as usize + 1;
            match state % 5 {
                0 => out.extend(std::iter::repeat_n((state >> 8) as u8, run)),
                1 => out.extend((0..run).map(|i| (state >> (i % 56)) as u8)),
                _ => out.extend_from_slice(&b"the quick brown fox jumps over the lazy dog, again and again "[..run.min(60)]),
            }
        }
        out.truncate(len);
        out
    }

    fn joined(data: &[u8], chunk: usize, level: u8) -> Vec<u8> {
        let mut compressor = Compressor::new(level).unwrap();
        let mut out = Vec::new();
        let mut chunks = data.chunks(chunk).peekable();
        if chunks.peek().is_none() {
            compressor.chunk(&[], Place::Last, &mut out);
        }
        while let Some(piece) = chunks.next() {
            let place = if chunks.peek().is_some() { Place::More } else { Place::Last };
            compressor.chunk(piece, place, &mut out);
        }
        out
    }

    #[test]
    fn joined_chunks_inflate_in_another_inflater_at_every_level_and_cut() {
        for level in 0..=12u8 {
            for (len, chunk) in [(0usize, 7usize), (1, 1), (5, 2), (70_000, 65_536), (300_000, 9_973), (1 << 20, 1 << 18), (200_001, 1)] {
                if chunk == 1 && len > 5 && level != 6 {
                    continue;
                }
                let data = mixed(len, 0x9E37_79B9 + u64::from(level));
                let stream = joined(&data, chunk, level);
                let mut back = Vec::new();
                flate2::read::DeflateDecoder::new(&stream[..]).read_to_end(&mut back).unwrap();
                assert!(back == data, "level {level}, {len} bytes in chunks of {chunk}");
                let mut own = vec![0u8; len];
                Decompressor::new().unwrap().inflate(&stream, &mut own).unwrap();
                assert!(own == data, "own inflate: level {level}, {len} bytes in chunks of {chunk}");
            }
        }
    }

    #[test]
    fn crc_continues_across_pieces() {
        let data = mixed(100_000, 3);
        let whole = crc32(0, &data);
        let (a, b) = data.split_at(33_333);
        assert_eq!(crc32(crc32(0, a), b), whole);
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn crcs_of_two_runs_join_to_the_crc_of_both() {
        let data = mixed(300_000, 11);
        for cut in [0usize, 1, 2, 255, 256, 65_535, 65_536, 123_457, 299_999, 300_000] {
            let (a, b) = data.split_at(cut);
            assert_eq!(crc32_join(crc32(0, a), crc32(0, b), b.len() as u64), crc32(0, &data), "cut at {cut}");
        }
    }

    #[test]
    fn inflater_takes_joined_chunks_in_any_cut_and_stops_at_the_end() {
        let data = mixed(700_001, 5);
        let mut stream = joined(&data, 65_536, 6);
        stream.extend_from_slice(b"descriptor after the stream");
        for (piece, room) in [(1usize, 7usize), (4_093, 65_536), (1 << 20, 1 << 20)] {
            let mut inflater = Inflater::new();
            let mut out = vec![0u8; room];
            let mut back = Vec::new();
            let mut fed = 0usize;
            for input in stream.chunks(piece) {
                let mut at = 0;
                while at < input.len() && !inflater.ended() {
                    let step = inflater.inflate(&input[at..], &mut out).unwrap();
                    at += step.read;
                    fed += step.read;
                    back.extend_from_slice(&out[..step.wrote]);
                }
            }
            assert!(inflater.ended(), "pieces of {piece}");
            assert!(back == data, "pieces of {piece}, room {room}");
            assert_eq!(fed, stream.len() - b"descriptor after the stream".len(), "pieces of {piece}");
            assert_eq!(inflater.inflate(b"more", &mut out).unwrap(), Step { read: 0, wrote: 0, ended: true });
        }
    }

    #[test]
    fn inflater_refuses_bad_data() {
        let mut out = vec![0u8; 1024];
        // Block type 3 does not exist.
        assert!(Inflater::new().inflate(&[0b111, 0, 0, 0], &mut out).is_err());
    }
}
