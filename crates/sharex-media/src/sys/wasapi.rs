//! Sound output on Windows through WASAPI's shared mode: the same small interface as PulseAudio on Linux (`pulse.rs`), a
//! stream that takes interleaved 32-bit floats, blocks while it holds enough, and says how late the sound is. The Video
//! player doesn't use it: the media engine plays its own sound.

use std::time::Duration;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioClock, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

/// `WAVE_FORMAT_IEEE_FLOAT`.
const FLOAT: u16 = 3;
/// 100 ns units in a second, as WASAPI counts time.
const UNITS: f64 = 10_000_000.0;

/// A playback stream of interleaved 32-bit float samples.
pub(crate) struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: IAudioClock,
    rate: f64,
    channels: usize,
    /// Frames the stream can hold.
    capacity: u32,
    written: u64,
    started: bool,
}

// SAFETY: WASAPI's objects are free-threaded, and `Output` is owned by one thread at a time.
unsafe impl Send for Output {}

impl Output {
    /// A stream on the default output device, or `None` when there is none to play on. `buffer` is how much sound the
    /// stream holds ahead, in seconds: it is also how late the sound is.
    pub(crate) fn open(rate: u32, channels: u8, buffer: f64, _stream_name: &str) -> Option<Output> {
        Self::try_open(rate, channels, buffer).inspect_err(|e| log::info!("no sound output: {e}")).ok()
    }

    fn try_open(rate: u32, channels: u8, buffer: f64) -> windows::core::Result<Output> {
        // SAFETY: plain COM calls with valid arguments; the format outlives the call that reads it. COM stays
        // initialised on the thread, which a second initialisation leaves as it is.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
            let frame = u16::from(channels) * 4;
            let format = WAVEFORMATEX {
                wFormatTag: FLOAT,
                nChannels: channels.into(),
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(frame),
                nBlockAlign: frame,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, (buffer * UNITS) as i64, 0, &format, None)?;
            let (render, clock) = (client.GetService()?, client.GetService()?);
            let capacity = client.GetBufferSize()?;
            Ok(Output { client, render, clock, rate: f64::from(rate), channels: channels.into(), capacity, written: 0, started: false })
        }
    }

    /// Plays `samples`, blocking while the stream is full. False when the stream broke (its device went away).
    pub(crate) fn write(&mut self, samples: &[f32]) -> bool {
        self.try_write(samples).inspect_err(|e| log::info!("the sound output stopped: {e}")).is_ok()
    }

    fn try_write(&mut self, mut samples: &[f32]) -> windows::core::Result<()> {
        while samples.len() >= self.channels {
            // SAFETY: the buffer has room for the frames asked for, and is given back before the next is taken.
            unsafe {
                let room = self.capacity - self.client.GetCurrentPadding()?.min(self.capacity);
                let frames = room.min((samples.len() / self.channels) as u32);
                if frames == 0 {
                    std::thread::sleep(Duration::from_millis(3));
                    continue;
                }
                let count = frames as usize * self.channels;
                let to = self.render.GetBuffer(frames)?;
                std::ptr::copy_nonoverlapping(samples.as_ptr(), to.cast::<f32>(), count);
                self.render.ReleaseBuffer(frames, 0)?;
                self.written += u64::from(frames);
                samples = &samples[count..];
                if !self.started {
                    self.client.Start()?;
                    self.started = true;
                }
            }
        }
        Ok(())
    }

    /// Seconds between a sample written now and when it is heard.
    pub(crate) fn latency(&mut self) -> f64 {
        let mut position = 0;
        // SAFETY: the clock fills the number it is given.
        let heard = unsafe { self.clock.GetFrequency().and_then(|f| self.clock.GetPosition(&mut position, None).map(|()| position as f64 / f.max(1) as f64)) }.unwrap_or(0.0);
        (self.written as f64 / self.rate - heard).max(0.0)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: a live client; stopping drops what it had not played.
        let _ = unsafe { self.client.Stop() };
    }
}
