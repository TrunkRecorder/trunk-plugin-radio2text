//! What's sent of a call besides its details: its audio as FLAC, and its voice frames gzipped.

use std::io::{Cursor, Write};
use std::path::Path;

use flac_codec::decode::FlacSampleReader;
use flac_codec::encode::{FlacSampleWriter, Options};

/// A 16-bit PCM WAV's samples (interleaved), rate and channels.
struct Pcm {
    samples: Vec<i32>,
    rate: u32,
    channels: u8,
}

/// The recorder's WAV, read. (None: not 16-bit PCM.)
fn read_wav(b: &[u8]) -> Option<Pcm> {
    if b.get(..4)? != b"RIFF" || b.get(8..12)? != b"WAVE" {
        return None;
    }
    let u16_at = |at: usize| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let (mut at, mut format) = (12, None);
    loop {
        let (id, size) = (b.get(at..at + 4)?, u32_at(at + 4)? as usize);
        let body = at + 8;
        if id == b"fmt " {
            if (u16_at(body)?, u16_at(body + 14)?) != (1, 16) {
                return None;
            }
            format = Some((u32_at(body + 4)?, u8::try_from(u16_at(body + 2)?).ok()?));
        } else if id == b"data" {
            let (rate, channels) = format?;
            // (A size never filled in: what's there is the audio.)
            let data = &b[body..body.saturating_add(size).min(b.len())];
            let samples = data.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s) as i32).collect();
            return Some(Pcm { samples, rate, channels });
        }
        at = body + size + (size & 1);
    }
}

/// `wav` as FLAC, decoded again to be sure not a sample changed.
fn flac(wav: &[u8]) -> Result<Vec<u8>, String> {
    let pcm = read_wav(wav).ok_or("not a 16-bit PCM WAV")?;
    let mut out = Cursor::new(Vec::new());
    let options = Options::best().no_padding().no_seektable();
    let said = |e: flac_codec::Error| e.to_string();
    // (Told how many samples there are, it says so in the header: the server reads the clip's length there.)
    let mut w = FlacSampleWriter::new(&mut out, options, pcm.rate, 16, pcm.channels, Some(pcm.samples.len() as u64)).map_err(said)?;
    w.write(&pcm.samples).map_err(said)?;
    w.finalize().map_err(said)?;
    let out = out.into_inner();
    let mut back = Vec::with_capacity(pcm.samples.len());
    FlacSampleReader::new(out.as_slice()).and_then(|mut r| r.read_to_end(&mut back)).map_err(said)?;
    if back != pcm.samples {
        return Err("it didn't decode to the same samples".into());
    }
    Ok(out)
}

/// The audio to send for a call.
pub struct Audio {
    pub bytes: Vec<u8>,
    pub file_name: &'static str,
    pub content_type: &'static str,
    /// Why it's the WAV and not FLAC.
    pub fell_back: Option<String>,
}

/// A WAV's bytes as the audio to send: FLAC, or the WAV itself if that can't be made.
pub fn audio_of(wav: Vec<u8>) -> Audio {
    match flac(&wav) {
        Ok(bytes) => Audio { bytes, file_name: "call.flac", content_type: "audio/flac", fell_back: None },
        Err(why) => Audio { bytes: wav, file_name: "call.wav", content_type: "audio/wav", fell_back: Some(why) },
    }
}

/// A call's frames file, gzipped: the `frames` part. None without a file, or with one that can't
/// be read or is empty (the clip is as good without it).
pub fn frames_part(file: Option<&Path>) -> Option<Vec<u8>> {
    let raw = std::fs::read(file?).ok().filter(|b| !b.is_empty())?;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(&raw).ok()?;
    gz.finish().ok()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A WAV of `samples` at 8 kHz, as the recorder writes them.
    pub fn wav(samples: &[i16]) -> Vec<u8> {
        let data = samples.len() as u32 * 2;
        let mut w = b"RIFF".to_vec();
        w.extend((36 + data).to_le_bytes());
        w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        w.extend(8000u32.to_le_bytes());
        w.extend(16000u32.to_le_bytes());
        w.extend(b"\x02\0\x10\0data");
        w.extend(data.to_le_bytes());
        w.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        w
    }

    /// Something like speech: tones coming and going, noise, and the loudest and quietest samples there are.
    fn noisy(n: usize) -> Vec<i16> {
        let mut seed = 7u32;
        let mut v: Vec<i16> = (0..n)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let t = i as f64 / 8000.0;
                ((t * 440.0 * std::f64::consts::TAU).sin() * 9000.0 * (t * 3.0).sin() + (seed >> 22) as f64) as i16
            })
            .collect();
        v[0] = i16::MIN;
        v[1] = i16::MAX;
        v
    }

    /// Read back by another decoder than the encoder's own; and the length is in the header, where the server looks.
    #[test]
    fn flac_is_lossless_and_says_its_length() {
        for n in [16_000, 20_001, 4096, 240_000] {
            let samples = noisy(n);
            let a = audio_of(wav(&samples));
            assert_eq!((a.file_name, a.content_type, a.fell_back), ("call.flac", "audio/flac", None));
            assert!(a.bytes.len() < n * 2, "smaller than the WAV");
            let b = &a.bytes;
            assert_eq!((&b[..4], b[4] & 0x7f), (&b"fLaC"[..], 0), "STREAMINFO first");
            assert_eq!(((b[18] as u32) << 12) | ((b[19] as u32) << 4) | (b[20] as u32 >> 4), 8000);
            assert_eq!((((b[21] & 0x0f) as u64) << 32) | u32::from_be_bytes(b[22..26].try_into().unwrap()) as u64, n as u64);
            let mut r = claxon::FlacReader::new(b.as_slice()).unwrap();
            assert_eq!((r.streaminfo().channels, r.streaminfo().bits_per_sample), (1, 16));
            let back: Vec<i16> = r.samples().map(|s| s.unwrap() as i16).collect();
            assert!(back == samples, "{n} samples");
        }
    }

    /// The same call encodes to the same bytes: the server knows a retry by them.
    #[test]
    fn flac_is_the_same_each_time() {
        let w = wav(&noisy(30_000));
        assert_eq!(audio_of(w.clone()).bytes, audio_of(w).bytes);
    }

    #[test]
    fn what_cant_be_flac_goes_as_it_is() {
        let mut eight_bit = wav(&[0; 8000]);
        eight_bit[34] = 8;
        for b in [eight_bit, b"RIFF".to_vec(), Vec::new(), wav(&[])[..30].to_vec()] {
            let a = audio_of(b.clone());
            assert_eq!((a.bytes, a.file_name), (b, "call.wav"));
            assert!(a.fell_back.is_some());
        }
    }

    #[test]
    fn frames_are_gzipped() {
        use std::io::Read;
        let dir = trunk_recorder_plugin::testing::temp_dir("r2t-frames");
        let (file, empty) = (dir.join("a.frames.jsonl"), dir.join("b.frames.jsonl"));
        let lines = "{\"pos_ms\":0,\"unit\":1,\"codec\":\"imbe\"}\n".repeat(50);
        std::fs::write(&file, &lines).unwrap();
        std::fs::write(&empty, "").unwrap();
        let gz = frames_part(Some(&file)).unwrap();
        assert_eq!(gz[..2], [0x1f, 0x8b]);
        let mut back = String::new();
        flate2::read::GzDecoder::new(gz.as_slice()).read_to_string(&mut back).unwrap();
        assert_eq!(back, lines);
        assert!(frames_part(None).is_none() && frames_part(Some(&empty)).is_none() && frames_part(Some(&dir.join("none"))).is_none());
    }
}
