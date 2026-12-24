//! Two continuous 48 kHz stereo float streams aligned to [`RecordingClock`] (`AudioMixer.cs`).
//!
//! Missing packets become silence, and slow endpoint clock drift is tracked with a
//! 32-tap Blackman-windowed sinc fractional resampler.

use crate::RecordingClock;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const NS_PER_SECOND: f64 = 1_000_000_000.0;
const FILTER_TAPS: usize = 32;
const FILTER_DELAY: usize = FILTER_TAPS / 2;
const FILTER_PHASES: usize = 128;
/// Ignore sub-42 microsecond packet timestamp variations.
const TIMESTAMP_JITTER: f64 = 2.0;

fn interpolation_table() -> &'static [[f32; FILTER_TAPS]; FILTER_PHASES + 1] {
    static TABLE: OnceLock<[[f32; FILTER_TAPS]; FILTER_PHASES + 1]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut filters = [[0.0f32; FILTER_TAPS]; FILTER_PHASES + 1];
        for (phase, filter) in filters.iter_mut().enumerate() {
            let mut sum = 0.0f64;
            for (tap, weight) in filter.iter_mut().enumerate() {
                let distance =
                    (tap as f64) - ((FILTER_DELAY - 1) as f64) - (phase as f64) / (FILTER_PHASES as f64);
                let sinc = if distance == 0.0 {
                    1.0
                } else {
                    let x = PI * distance;
                    x.sin() / x
                };
                let window = 0.42
                    + 0.5 * (PI * distance / (FILTER_DELAY as f64)).cos()
                    + 0.08 * (2.0 * PI * distance / (FILTER_DELAY as f64)).cos();
                let value = (sinc * window) as f32;
                *weight = value;
                sum += value as f64;
            }
            let inv = (1.0 / sum) as f32;
            for weight in filter.iter_mut() {
                *weight *= inv;
            }
        }
        filters
    })
}

struct StreamState {
    segment: i64,
    next_frame: i64,
    phase: f64,
    step: f64,
    input: Vec<f32>,
}

impl StreamState {
    fn new() -> Self {
        Self {
            segment: i64::MIN,
            next_frame: 0,
            phase: 0.0,
            step: 1.0,
            input: vec![0.0; 1024 * AudioMixer::CHANNELS],
        }
    }
}

struct MixerState {
    samples: [Vec<f32>; 2],
    positions: [Vec<i64>; 2],
    streams: [StreamState; 2],
    consumed: i64,
}

/// Mixes system loopback (`SOURCE_SYSTEM`) and microphone (`SOURCE_MICROPHONE`) stereo streams
/// into 48 kHz interleaved 16-bit PCM aligned to a shared [`RecordingClock`].
pub struct AudioMixer {
    clock: Arc<RecordingClock>,
    state: Mutex<MixerState>,
    discontinuities: AtomicU64,
}

impl AudioMixer {
    pub const SAMPLE_RATE: u32 = 48_000;
    pub const CHANNELS: usize = 2;
    pub const SOURCE_SYSTEM: usize = 0;
    pub const SOURCE_MICROPHONE: usize = 1;
    const CAPACITY: usize = (Self::SAMPLE_RATE as usize) * 2;

    pub fn new(clock: Arc<RecordingClock>) -> Self {
        Self {
            clock,
            state: Mutex::new(MixerState {
                samples: [
                    vec![0.0; Self::CAPACITY * Self::CHANNELS],
                    vec![0.0; Self::CAPACITY * Self::CHANNELS],
                ],
                positions: [vec![i64::MIN; Self::CAPACITY], vec![i64::MIN; Self::CAPACITY]],
                streams: [StreamState::new(), StreamState::new()],
                consumed: 0,
            }),
            discontinuities: AtomicU64::new(0),
        }
    }

    pub fn discontinuities(&self) -> u64 {
        self.discontinuities.load(Ordering::Relaxed)
    }

    pub fn mark_discontinuity(&self) {
        self.discontinuities.fetch_add(1, Ordering::Relaxed);
    }

    /// Writes `frames` interleaved stereo float samples for `source` (`0` = system, `1` = microphone)
    /// captured at monotonic `timestamp_ns`. Passing an empty `packet` writes silence.
    pub fn write(
        &self,
        source: usize,
        timestamp_ns: i64,
        frames: usize,
        packet: &[f32],
        gain: f32,
        discontinuity: bool,
    ) {
        if source >= 2 || frames == 0 {
            return;
        }
        let Some((relative_ns, segment)) = self.clock.try_map(timestamp_ns) else {
            return;
        };
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 4.0)
        } else {
            0.0
        };
        let sample_rate = Self::SAMPLE_RATE as f64;
        let first = (relative_ns as f64) * sample_rate / NS_PER_SECOND;
        let filters = interpolation_table();

        let mut state = self.state.lock().unwrap();
        let consumed = state.consumed;
        let MixerState {
            samples,
            positions,
            streams,
            ..
        } = &mut *state;
        let stream = &mut streams[source];
        let ring_samples = &mut samples[source];
        let ring_positions = &mut positions[source];

        let error = first - ((stream.next_frame as f64) - stream.phase / stream.step);
        if stream.segment != segment || discontinuity || error.abs() > sample_rate * 0.05 {
            // Only start, resume, or a genuine capture gap may reposition the stream.
            stream.segment = segment;
            stream.next_frame = first.round() as i64;
            stream.phase = 0.0;
            stream.step = 1.0;
            stream.input[..FILTER_TAPS * Self::CHANNELS].fill(0.0);
        } else {
            // Follow slow endpoint clock drift by changing the interpolation rate smoothly.
            let correction = (error.abs() - TIMESTAMP_JITTER).max(0.0).copysign(error);
            let target_step = (1.0 - correction / (sample_rate * 2.0)).clamp(0.995, 1.005);
            stream.step +=
                (target_step - stream.step) * ((frames as f64) / (sample_rate * 0.5)).min(1.0);
        }

        let needed = (frames + FILTER_TAPS) * Self::CHANNELS;
        if stream.input.len() < needed {
            stream.input.resize(needed, 0.0);
        }
        let dst_start = FILTER_TAPS * Self::CHANNELS;
        let dst_len = frames * Self::CHANNELS;
        let dst = &mut stream.input[dst_start..dst_start + dst_len];
        if packet.is_empty() {
            dst.fill(0.0);
        } else {
            let copy_len = packet.len().min(dst_len);
            dst[..copy_len].copy_from_slice(&packet[..copy_len]);
            if copy_len < dst_len {
                dst[copy_len..].fill(0.0);
            }
        }

        let mut phase = stream.phase;
        let limit = (frames as f64) - (FILTER_DELAY as f64);
        while phase < limit {
            let index = phase.floor() as isize;
            let fraction = (phase - (index as f64)) as f32;
            let position = stream.next_frame;
            stream.next_frame += 1;

            if position >= consumed && position < consumed + Self::CAPACITY as i64 {
                let base_offset = ((index + FILTER_TAPS as isize) as usize) * Self::CHANNELS;
                let (left, right) = if fraction == 0.0 {
                    // Preserve exact samples when no rate correction is needed.
                    (stream.input[base_offset], stream.input[base_offset + 1])
                } else {
                    let filter_phase = fraction * (FILTER_PHASES as f32);
                    let filter_index = (filter_phase as usize).min(FILTER_PHASES - 1);
                    let blend = filter_phase - (filter_index as f32);
                    let first_filter = &filters[filter_index];
                    let next_filter = &filters[filter_index + 1];
                    let mut offset = base_offset - (FILTER_DELAY - 1) * Self::CHANNELS;
                    let mut l = 0.0f32;
                    let mut r = 0.0f32;
                    for tap in 0..FILTER_TAPS {
                        let weight = first_filter[tap] + (next_filter[tap] - first_filter[tap]) * blend;
                        l += stream.input[offset] * weight;
                        r += stream.input[offset + 1] * weight;
                        offset += Self::CHANNELS;
                    }
                    (l, r)
                };

                let slot = position.rem_euclid(Self::CAPACITY as i64) as usize;
                ring_positions[slot] = position;
                ring_samples[slot * Self::CHANNELS] = left * gain;
                ring_samples[slot * Self::CHANNELS + 1] = right * gain;
            }
            phase += stream.step;
        }

        // Retain filter history and lookahead across packet boundaries.
        stream.phase = phase - (frames as f64);
        stream
            .input
            .copy_within(frames * Self::CHANNELS..(frames + FILTER_TAPS) * Self::CHANNELS, 0);
    }

    /// The audio frame at timeline time `ns` (rounded down).
    pub fn ns_to_frames(ns: i64) -> i64 {
        ((ns as i128) * (Self::SAMPLE_RATE as i128) / 1_000_000_000) as i64
    }

    /// The timeline time of audio frame `frames`, in nanoseconds (rounded down).
    pub fn frames_to_ns(frames: i64) -> i64 {
        ((frames as i128) * 1_000_000_000 / (Self::SAMPLE_RATE as i128)) as i64
    }

    /// Reads interleaved stereo 16-bit PCM starting at `first_frame` into `destination`.
    /// Any unwritten frames (gaps) produce silence (`0`).
    pub fn read(&self, first_frame: i64, destination: &mut [i16]) {
        // Deterministic clipping.
        self.read_as(first_frame, destination, |value| ((value * 32767.0) as i32).clamp(i16::MIN as i32, i16::MAX as i32) as i16);
    }

    /// [`Self::read`] in 32-bit float, which goes over 1 where the mix does.
    pub fn read_float(&self, first_frame: i64, destination: &mut [f32]) {
        self.read_as(first_frame, destination, |value| value);
    }

    fn read_as<T: Default>(&self, first_frame: i64, destination: &mut [T], convert: impl Fn(f32) -> T) {
        let mut state = self.state.lock().unwrap();
        let frame_count = destination.len() / Self::CHANNELS;
        for i in 0..frame_count {
            let position = first_frame + (i as i64);
            let slot = position.rem_euclid(Self::CAPACITY as i64) as usize;
            for channel in 0..Self::CHANNELS {
                let mut value = 0.0f32;
                for source in 0..2 {
                    if state.positions[source][slot] == position {
                        value += state.samples[source][slot * Self::CHANNELS + channel];
                    }
                }
                // NaN from a broken endpoint becomes silence.
                destination[i * Self::CHANNELS + channel] = if value.is_finite() { convert(value) } else { T::default() };
            }
        }
        state.consumed = first_frame + (frame_count as i64);
    }
}

/// Takes the sound out of an [`AudioMixer`] from the start of the recording on, in blocks of 10 ms.
pub(crate) struct AudioPump {
    mixer: Arc<AudioMixer>,
    block: [i16; 480 * AudioMixer::CHANNELS],
    next_frame: i64,
}

impl AudioPump {
    pub(crate) fn new(mixer: Arc<AudioMixer>) -> Self {
        Self { mixer, block: [0; 480 * AudioMixer::CHANNELS], next_frame: 0 }
    }

    /// Hands what there is up to timeline time `until_ns` to `write`, each block with its first frame. Only whole blocks
    /// are read unless `partial`, which also reads the rest.
    pub(crate) fn drain_until(
        &mut self,
        until_ns: i64,
        partial: bool,
        mut write: impl FnMut(&[i16], i64) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let end_frame = AudioMixer::ns_to_frames(until_ns.max(0));
        let block_frames = (self.block.len() / AudioMixer::CHANNELS) as i64;
        while self.next_frame + block_frames <= end_frame || (partial && self.next_frame < end_frame) {
            let count = block_frames.min(end_frame - self.next_frame);
            let out = &mut self.block[..count as usize * AudioMixer::CHANNELS];
            self.mixer.read(self.next_frame, out);
            write(out, self.next_frame)?;
            self.next_frame += count;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_both_sources_with_gain_and_clipping() {
        let clock = Arc::new(RecordingClock::new());
        clock.start(0);
        let mixer = AudioMixer::new(Arc::clone(&clock));

        let n = 256;
        let sys_pkt = vec![0.25f32; n * 2];
        let mic_pkt = vec![0.50f32; n * 2];

        // Write two consecutive packets so filter lookahead flushes the first 256 frames.
        mixer.write(AudioMixer::SOURCE_SYSTEM, 0, n, &sys_pkt, 2.0, false); // 0.5
        mixer.write(AudioMixer::SOURCE_SYSTEM, AudioMixer::frames_to_ns(n as i64), n, &sys_pkt, 2.0, false);
        mixer.write(AudioMixer::SOURCE_MICROPHONE, 0, n, &mic_pkt, 0.5, false); // 0.25
        mixer.write(AudioMixer::SOURCE_MICROPHONE, AudioMixer::frames_to_ns(n as i64), n, &mic_pkt, 0.5, false);

        let mut out = vec![0i16; 128 * 2];
        mixer.read(0, &mut out);
        let expected = (0.75 * 32767.0) as i16;
        assert!(out.iter().all(|&s| s == expected), "got {:?} expected {expected}", &out[..8]);

        // Overdrive gain clips cleanly to i16::MAX without wrapping.
        let loud = vec![1.0f32; n * 2];
        mixer.write(AudioMixer::SOURCE_SYSTEM, AudioMixer::frames_to_ns(512), n, &loud, 4.0, true);
        mixer.write(AudioMixer::SOURCE_SYSTEM, AudioMixer::frames_to_ns(512 + n as i64), n, &loud, 4.0, false);
        let mut clipped = vec![0i16; 64 * 2];
        mixer.read(512, &mut clipped);
        assert!(clipped.iter().all(|&s| s == i16::MAX));
    }

    #[test]
    fn gaps_become_silence_and_nan_does_not_propagate() {
        let clock = Arc::new(RecordingClock::new());
        clock.start(1_000_000);
        let mixer = AudioMixer::new(Arc::clone(&clock));

        // Write at frame 0..256, leave a large gap (5000 frames > 50 ms), then write at 5000..5256.
        let tone = vec![0.5f32; 256 * 2];
        mixer.write(AudioMixer::SOURCE_SYSTEM, 1_000_000, 256, &tone, 1.0, false);
        mixer.write(
            AudioMixer::SOURCE_SYSTEM,
            1_000_000 + AudioMixer::frames_to_ns(256),
            256,
            &tone,
            1.0,
            false,
        );
        mixer.write(
            AudioMixer::SOURCE_SYSTEM,
            1_000_000 + AudioMixer::frames_to_ns(5000),
            256,
            &tone,
            1.0,
            false,
        );
        mixer.write(
            AudioMixer::SOURCE_SYSTEM,
            1_000_000 + AudioMixer::frames_to_ns(5256),
            256,
            &tone,
            1.0,
            false,
        );

        let mut gap = vec![123i16; 100 * 2];
        mixer.read(1000, &mut gap);
        assert!(gap.iter().all(|&s| s == 0), "unwritten gap must be silence");

        let mut after_gap = vec![0i16; 64 * 2];
        mixer.read(5000, &mut after_gap);
        assert!(after_gap.iter().all(|&s| s == (0.5 * 32767.0) as i16));

        // NaN sample becomes 0 rather than poisoning output.
        let mut bad = vec![f32::NAN; 128 * 2];
        bad[0] = f32::INFINITY;
        mixer.write(AudioMixer::SOURCE_MICROPHONE, 1_000_000 + AudioMixer::frames_to_ns(6000), 128, &bad, 1.0, true);
        mixer.write(
            AudioMixer::SOURCE_MICROPHONE,
            1_000_000 + AudioMixer::frames_to_ns(6128),
            128,
            &bad,
            1.0,
            false,
        );
        let mut nan_out = vec![99i16; 32 * 2];
        mixer.read(6000, &mut nan_out);
        assert!(nan_out.iter().all(|&s| s == 0));
    }

    #[test]
    fn drift_resampler_preserves_dc_and_smoothly_tracks_clock_error() {
        let clock = Arc::new(RecordingClock::new());
        clock.start(0);
        let mixer = AudioMixer::new(Arc::clone(&clock));

        // Inject a 200-frame (~4 ms) clock drift (well below the 50 ms reposition threshold)
        // so the windowed-sinc resampler engages with fractional phases.
        let pkt = vec![0.4f32; 480 * 2];
        mixer.write(AudioMixer::SOURCE_SYSTEM, 0, 480, &pkt, 1.0, false);
        mixer.write(
            AudioMixer::SOURCE_SYSTEM,
            AudioMixer::frames_to_ns(480 + 200),
            480,
            &pkt,
            1.0,
            false,
        );
        mixer.write(
            AudioMixer::SOURCE_SYSTEM,
            AudioMixer::frames_to_ns(960 + 200),
            480,
            &pkt,
            1.0,
            false,
        );

        let mut out = vec![0i16; 700 * 2];
        mixer.read(0, &mut out);
        // After the initial 16-tap filter warmup, DC level of 0.4 should stay within 1 LSB.
        let target = (0.4 * 32767.0) as i16;
        for &sample in &out[64..600 * 2] {
            assert!(
                (sample as i32 - target as i32).abs() <= 2,
                "resampler drifted DC: got {sample}, expected ~{target}"
            );
        }
    }

    #[test]
    fn ignores_packets_while_paused_and_tracks_discontinuities() {
        let clock = Arc::new(RecordingClock::new());
        clock.start(0);
        let mixer = AudioMixer::new(Arc::clone(&clock));
        assert_eq!(mixer.discontinuities(), 0);
        mixer.mark_discontinuity();
        assert_eq!(mixer.discontinuities(), 1);

        clock.pause_at(10_000_000);
        let tone = vec![0.5f32; 256 * 2];
        mixer.write(AudioMixer::SOURCE_SYSTEM, 15_000_000, 256, &tone, 1.0, false);

        let mut out = vec![0i16; 128 * 2];
        mixer.read(0, &mut out);
        assert!(out.iter().all(|&s| s == 0));
    }
}
