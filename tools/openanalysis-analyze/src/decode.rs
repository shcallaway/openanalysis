//! Audio decoding via symphonia (same stack the Hypnosis app uses).
//!
//! [`AudioStream`] is THE symphonia decode loop for the whole workspace:
//! open → probe → track select → decoder → packet loop, with one shared
//! error-tolerance policy (EOF and `ResetRequired` end the stream, a frame that
//! cannot be decoded becomes silence of the same length so the timeline holds,
//! anything else is fatal). rbexport's full-track mono
//! decode ([`decode_file`]) and hypnosis-core's analysis loops (BPM/key,
//! chromaprint fingerprint, waveform peaks) all drive it; each caller owns
//! only its aggregation, so the sample stream every consumer sees is
//! byte-for-byte what the four hand-rolled loops used to produce.

use crate::error::Error as RbError;
use std::ops::ControlFlow;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::conv::ConvertibleSample;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::sample::Sample;
use symphonia::core::units::{Time, TimeBase};

/// Which container track to decode. The two historical loops picked tracks
/// differently; both selections are preserved so decoded output is
/// unchanged for every existing caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSelect {
    /// The container's default track (hypnosis-core's analysis loops).
    Default,
    /// The first track with a non-NULL codec (rbexport's full decode).
    FirstDecodable,
}

/// Stream parameters known before decoding, from the container/codec
/// headers. All optional — callers enforce what they actually need.
#[derive(Debug, Clone, Copy)]
pub struct StreamInfo {
    pub sample_rate: Option<u32>,
    pub channels: Option<usize>,
    /// Total frames per the header, when the container declares it.
    pub n_frames: Option<u64>,
}

/// An opened, probed audio file ready to stream decoded samples.
pub struct AudioStream {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    info: StreamInfo,
    time_base: Option<TimeBase>,
}

impl AudioStream {
    /// Open + probe `path` and prepare a decoder for the selected track.
    pub fn open(path: &Path, select: TrackSelect) -> Result<Self, RbError> {
        let file = std::fs::File::open(path)
            .map_err(|e| RbError::Io(format!("open {}: {e}", path.display())))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        // Gapless on: trim the encoder delay and padding the LAME header
        // declares, as CoreAudio does, so analysis, cue capture and the
        // streamed deck share one timebase (DECK-13; docs/grid-truth.md
        // measured 1105 samples of drift without it).
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .map_err(|e| RbError::Decode(format!("probe: {e}")))?;
        let format = probed.format;
        let track = match select {
            TrackSelect::Default => format
                .default_track()
                .ok_or_else(|| RbError::Decode("no default audio track".into()))?,
            TrackSelect::FirstDecodable => format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
                .ok_or_else(|| RbError::Decode("no audio track".into()))?,
        };
        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| RbError::Decode(format!("decoder: {e}")))?;
        let info = StreamInfo {
            sample_rate: codec_params.sample_rate,
            channels: codec_params.channels.map(|c| c.count()),
            n_frames: codec_params.n_frames,
        };
        Ok(Self {
            format,
            decoder,
            track_id,
            info,
            time_base: codec_params.time_base,
        })
    }

    /// Position the stream so that decoding resumes at or before `frame`;
    /// returns how many decoded frames to drop before the one at `frame`
    /// (a container seeks to a packet boundary, never past the target).
    /// The decoder is reset, so the next packets decode cleanly.
    pub fn seek_to_frame(&mut self, frame: u64) -> Result<u64, RbError> {
        let sr = self
            .info
            .sample_rate
            .ok_or_else(|| RbError::Decode("seek: unknown sample rate".into()))?;
        let srf = f64::from(sr);
        let time = Time::new(frame / u64::from(sr), (frame % u64::from(sr)) as f64 / srf);
        let seeked = self
            .format
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| RbError::Decode(format!("seek: {e}")))?;
        self.decoder.reset();
        let to_frames = |ts: u64| -> u64 {
            match self.time_base {
                Some(tb) => {
                    let t = tb.calc_time(ts);
                    t.seconds * u64::from(sr) + (t.frac * srf).round() as u64
                }
                None => ts,
            }
        };
        let actual = to_frames(seeked.actual_ts);
        if actual > frame {
            return Err(RbError::Decode(format!(
                "seek landed after the target: {actual} > {frame}"
            )));
        }
        Ok(frame - actual)
    }

    /// Header-derived stream parameters (available before decoding).
    pub fn info(&self) -> StreamInfo {
        self.info
    }

    /// Decode the whole stream, handing each decoded packet's interleaved
    /// samples to `on_chunk` as `(samples, channels, sample_rate)`, where
    /// `channels`/`sample_rate` come from that packet's signal spec
    /// (`channels` is clamped to at least 1). Return
    /// [`ControlFlow::Break`] to stop early.
    ///
    /// Error tolerance (identical to all four pre-consolidation loops):
    /// `UnexpectedEof` and `ResetRequired` end the stream normally, a
    /// `DecodeError` yields silence for the frame (its length is the packet's, after
    /// any gapless trim), any other packet/decode error is fatal.
    ///
    /// Silence, not a skip: an MP3's first frames can point at bit-reservoir data
    /// that is not there (a file cut from a longer stream) and fail to decode. Dropping
    /// them moved everything after them earlier by their length (4 frames, 3,406
    /// samples, on one real file); CoreAudio and ffmpeg both keep the time and output
    /// silence.
    pub fn decode_chunks<S>(
        &mut self,
        mut on_chunk: impl FnMut(&[S], usize, u32) -> ControlFlow<()>,
    ) -> Result<(), RbError>
    where
        S: Sample + ConvertibleSample,
    {
        let mut buf: Option<SampleBuffer<S>> = None;
        // The layout of the last decoded frame, for the silence of one that fails.
        let mut last_layout: Option<(usize, u32)> = None;
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(SymphoniaError::ResetRequired) => break,
                Err(e) => return Err(RbError::Decode(format!("packet: {e}"))),
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymphoniaError::DecodeError(_)) => {
                    let layout = last_layout
                        .or_else(|| Some((self.info.channels?.max(1), self.info.sample_rate?)));
                    let frames = usize::try_from(packet.dur()).unwrap_or(0).min(1 << 16);
                    if let (Some((channels, rate)), true) = (layout, frames > 0) {
                        let silence = vec![S::MID; frames * channels];
                        if let ControlFlow::Break(()) = on_chunk(&silence, channels, rate) {
                            break;
                        }
                    }
                    continue;
                }
                Err(e) => return Err(RbError::Decode(format!("decode: {e}"))),
            };
            let spec = *decoded.spec();
            let channels = spec.channels.count().max(1);
            last_layout = Some((channels, spec.rate));
            let sbuf =
                buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
            sbuf.copy_interleaved_ref(decoded);
            if let ControlFlow::Break(()) = on_chunk(sbuf.samples(), channels, spec.rate) {
                break;
            }
        }
        Ok(())
    }
}

/// Decoded audio: mono samples + rate.
pub struct DecodedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl DecodedAudio {
    pub fn duration_secs(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.sample_rate)
    }
}

/// Decode an audio file to mono f32.
pub fn decode_file(path: &std::path::Path) -> Result<DecodedAudio, RbError> {
    let mut stream = AudioStream::open(path, TrackSelect::FirstDecodable)?;
    let mut samples: Vec<f32> = Vec::new();
    let mut sample_rate = 0u32;
    stream.decode_chunks::<f32>(|interleaved, channels, rate| {
        sample_rate = rate;
        samples.reserve(interleaved.len() / channels);
        for frame in interleaved.chunks_exact(channels) {
            samples.push(frame.iter().sum::<f32>() / channels as f32);
        }
        ControlFlow::Continue(())
    })?;
    if samples.is_empty() || sample_rate == 0 {
        return Err(RbError::Decode("no audio decoded".into()));
    }
    Ok(DecodedAudio {
        samples,
        sample_rate,
    })
}
