//! De AAC (dentro de MP4) a sonido.

use super::source::{Remote, Watch};
use crate::wasapi::Frame;
use anyhow::{anyhow, Result};
use symphonia::core::audio::{AudioBufferRef, SampleBuffer};
use symphonia::core::codecs::{Decoder as Codec, DecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::units::Time;

pub struct Decoder {
    format: Box<dyn FormatReader>,
    codec: Box<dyn Codec>,
    track: u32,
    pub rate: u32,
    samples: Option<SampleBuffer<f32>>,
    pub source: Watch,
}

impl Decoder {
    pub fn open(source: Remote) -> Result<Self> {
        let watch = source.watch();
        let stream = MediaSourceStream::new(Box::new(source), Default::default());
        let options = FormatOptions { enable_gapless: true, ..Default::default() };
        let format = symphonia::default::get_probe().format(&Default::default(), stream, &options, &Default::default())?.format;
        let track = format.default_track().ok_or_else(|| anyhow!("La canción llegó sin sonido"))?;
        let codec = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
        let rate = track.codec_params.sample_rate.ok_or_else(|| anyhow!("La canción llegó sin frecuencia"))?;
        watch.allow_jumps();
        Ok(Self { source: watch, track: track.id, rate, codec, samples: None, format })
    }

    /// Añade a `out` el siguiente trocito. `false` al acabar la canción.
    pub fn next(&mut self, out: &mut Vec<Frame>) -> Result<bool> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != self.track {
                continue;
            }
            match self.codec.decode(&packet) {
                Ok(b) => {
                    copy(&mut self.samples, b, out);
                    return Ok(true);
                }
                // Un trocito dañado se salta.
                Err(Error::DecodeError(_)) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }

    pub fn seek(&mut self, ms: u64) -> Result<()> {
        let time = Time::new(ms / 1000, (ms % 1000) as f64 / 1000.0);
        self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) })?;
        self.codec.reset();
        Ok(())
    }
}

fn copy(slot: &mut Option<SampleBuffer<f32>>, b: AudioBufferRef<'_>, out: &mut Vec<Frame>) {
    let (spec, frames) = (*b.spec(), b.capacity() as u64);
    let channels = spec.channels.count().max(1);
    if slot.as_ref().is_none_or(|s| s.capacity() < frames as usize * channels) {
        *slot = Some(SampleBuffer::new(frames, spec));
    }
    let s = slot.as_mut().expect("se acaba de crear");
    s.copy_interleaved_ref(b);
    out.extend(s.samples().chunks_exact(channels).map(|c| [c[0], c[channels.min(2) - 1]]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::source::tests::serve;

    /// Frecuencia de un trozo, contando cuántas veces cruza el cero.
    fn hz(d: &mut Decoder) -> f32 {
        let mut b = Vec::new();
        while b.len() < d.rate as usize / 4 {
            assert!(d.next(&mut b).unwrap());
        }
        let b = &b[b.len() / 5..];
        let crossings = b.windows(2).filter(|w| (w[0][0] < 0.0) != (w[1][0] < 0.0)).count();
        crossings as f32 / 2.0 / (b.len() as f32 / d.rate as f32)
    }

    /// 4 s a 440 Hz y 4 s a 880 Hz, troceado como lo sirve YouTube.
    #[test]
    fn plays_and_jumps() {
        let data = include_bytes!("../../assets/youtube/pruebas/tono.m4a").to_vec();
        let size = data.len() as u64;
        let mut d = Decoder::open(Remote::open(serve(data), size, ureq::Agent::new())).unwrap();
        assert_eq!(d.rate, 44_100);
        assert!(d.source.ready());
        assert!((hz(&mut d) - 440.0).abs() < 12.0);
        d.seek(6_000).unwrap();
        assert!((hz(&mut d) - 880.0).abs() < 12.0);
        d.seek(1_000).unwrap();
        assert!((hz(&mut d) - 440.0).abs() < 12.0);
        let (mut b, mut n) = (Vec::new(), 0);
        while d.next(&mut b).unwrap() {
            n += b.len();
            b.clear();
        }
        let secs = n as f32 / d.rate as f32;
        assert!((6.5..7.2).contains(&secs), "quedaban {secs} s");
    }
}
