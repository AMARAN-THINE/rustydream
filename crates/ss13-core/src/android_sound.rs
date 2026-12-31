// The test on the desktop only decodes.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]
//! What Android has instead of PulseAudio and libsndfile: its AAudio, and a decoder in Rust.
use crate::sound::{function, library, Pcm, BLOCK, RATE};
use std::ffi::{c_int, c_void};

/// The loudspeaker; the same calls as the desktop's `Pulse`. Stays on the sound thread.
pub struct Pulse {
    stream: *mut c_void,
    write: unsafe extern "C" fn(*mut c_void, *const c_void, i32, i64) -> i32,
    close: unsafe extern "C" fn(*mut c_void) -> i32,
}

impl Pulse {
    pub fn open() -> Result<Pulse, String> {
        type Set = unsafe extern "C" fn(*mut c_void, i32);
        type Call = unsafe extern "C" fn(*mut c_void) -> i32;
        let lib = library(c"libaaudio.so").ok_or("no libaaudio.so")?;
        // SAFETY: types as in aaudio/AAudio.h; the builder is ours until it is deleted.
        unsafe {
            let new: unsafe extern "C" fn(*mut *mut c_void) -> i32 = function(lib, c"AAudio_createStreamBuilder").ok_or("no AAudio")?;
            let open: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> i32 = function(lib, c"AAudioStreamBuilder_openStream").ok_or("no openStream")?;
            let (write, close) = (function(lib, c"AAudioStream_write").ok_or("no write")?, function(lib, c"AAudioStream_close").ok_or("no close")?);
            let start: Call = function(lib, c"AAudioStream_requestStart").ok_or("no requestStart")?;
            let delete: Call = function(lib, c"AAudioStreamBuilder_delete").ok_or("no delete")?;
            let mut b = std::ptr::null_mut();
            if new(&mut b) != 0 || b.is_null() {
                return Err("no stream builder".into());
            }
            // Format 2 is float. Four blocks ahead, as on the desktop.
            for (name, v) in [(c"AAudioStreamBuilder_setFormat", 2), (c"AAudioStreamBuilder_setChannelCount", 2), (c"AAudioStreamBuilder_setSampleRate", RATE as i32), (c"AAudioStreamBuilder_setBufferCapacityInFrames", 4 * BLOCK as i32)] {
                if let Some(set) = function::<Set>(lib, name) {
                    set(b, v);
                }
            }
            let mut stream = std::ptr::null_mut();
            let e = open(b, &mut stream);
            delete(b);
            if e != 0 || stream.is_null() {
                return Err(format!("AAudio error {e}"));
            }
            let p = Pulse { stream, write, close };
            match start(stream) {
                0 => Ok(p),
                e => Err(format!("AAudio error {e}")),
            }
        }
    }

    /// False if the stream is lost: another output was plugged in, say.
    pub fn write(&self, block: &[f32]) -> bool {
        let frames = (block.len() / 2) as i32;
        // SAFETY: the stream is open, and `block` has that many frames of two. Waits for room, a second at most.
        unsafe { (self.write)(self.stream, block.as_ptr().cast(), frames, 1_000_000_000) >= 0 as c_int }
    }
}

impl Drop for Pulse {
    fn drop(&mut self) {
        // SAFETY: open until now.
        unsafe { (self.close)(self.stream) };
    }
}

/// Ogg Vorbis, MP3 and WAV.
pub fn decode(b: &[u8], longest: usize) -> Option<Pcm> {
    use symphonia::core::{audio::SampleBuffer, errors::Error, io::MediaSourceStream};
    let source = MediaSourceStream::new(Box::new(std::io::Cursor::new(b.to_vec())), Default::default());
    let mut format = symphonia::default::get_probe().format(&Default::default(), source, &Default::default(), &Default::default()).ok()?.format;
    let track = format.default_track()?.clone();
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &Default::default()).ok()?;
    let (mut data, mut channels, mut rate) = (vec![], 0, 0);
    while data.len() < longest {
        let Ok(packet) = format.next_packet() else { break };
        match decoder.decode(&packet) {
            Ok(a) => {
                (channels, rate) = (a.spec().channels.count(), a.spec().rate);
                let mut part = SampleBuffer::<i16>::new(a.capacity() as u64, *a.spec());
                part.copy_interleaved_ref(a);
                data.extend_from_slice(part.samples());
            }
            Err(Error::DecodeError(_)) => {}
            Err(_) => break,
        }
    }
    (channels > 0 && (1000..=768_000).contains(&rate)).then_some(Pcm { data, channels, rate: rate as f64 })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tone() {
        let p = super::decode(include_bytes!("../tests/data/a440.ogg"), usize::MAX).unwrap();
        assert!(p.channels > 0 && p.data.len() > 1000 && p.data.iter().any(|s| s.unsigned_abs() > 500));
        assert!(super::decode(b"no sound", 100).is_none());
    }
}
