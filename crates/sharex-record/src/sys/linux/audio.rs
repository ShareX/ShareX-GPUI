//! Native Linux audio enumeration and loopback/microphone capture (PipeWire + pactl/parec fallback).

use crate::{AudioDevice, AudioMixer, RecordingClock};
use super::StreamReady;
use anyhow::{Context, Result, anyhow, bail};
use pipewire::context::ContextRc;
use pipewire::keys::{MEDIA_CATEGORY, MEDIA_ROLE, MEDIA_TYPE, STREAM_CAPTURE_SINK};
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pipewire::spa::pod::Pod;
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::utils::Direction;
use pipewire::stream::{StreamFlags, StreamRc, StreamState};
use std::io::{Cursor, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Lists active system audio loopback endpoints (`<sink>.monitor`).
pub fn list_system_audio_devices() -> Result<Vec<AudioDevice>> {
    if let Some(output) = run_command_stdout("pactl", &["list", "sinks"]) {
        return Ok(parse_pactl_sinks(&output));
    }
    Ok(list_pipewire_nodes_by_class("Audio/Sink")
        .into_iter()
        .map(|d| AudioDevice {
            id: format!("{}.monitor", d.id),
            name: d.name,
        })
        .collect())
}

/// Lists active microphone / audio input endpoints (excluding `.monitor` loopback sources).
pub fn list_microphones() -> Result<Vec<AudioDevice>> {
    if let Some(output) = run_command_stdout("pactl", &["list", "sources"]) {
        return Ok(parse_pactl_microphones(&output));
    }
    Ok(list_pipewire_nodes_by_class("Audio/Source"))
}

/// Resolves the default system audio loopback endpoint (`<default_sink>.monitor`).
pub fn default_system_audio_device() -> Result<Option<AudioDevice>> {
    let devices = list_system_audio_devices()?;
    if let Some(stdout) = run_command_stdout("pactl", &["get-default-sink"])
        && let Some(default_sink) = parse_pactl_default_name(&stdout)
    {
        let monitor_id = format!("{default_sink}.monitor");
        if let Some(found) = devices.iter().find(|d| d.id == monitor_id) {
            return Ok(Some(found.clone()));
        }
        return Ok(Some(AudioDevice {
            id: monitor_id,
            name: default_sink,
        }));
    }
    Ok(devices.into_iter().next())
}

/// Resolves the default microphone endpoint.
pub fn default_microphone() -> Result<Option<AudioDevice>> {
    let devices = list_microphones()?;
    if let Some(stdout) = run_command_stdout("pactl", &["get-default-source"])
        && let Some(default_src) = parse_pactl_default_name(&stdout)
    {
        if default_src.ends_with(".monitor") {
            return Ok(devices.into_iter().next());
        }
        if let Some(found) = devices.iter().find(|d| d.id == default_src) {
            return Ok(Some(found.clone()));
        }
        return Ok(Some(AudioDevice {
            id: default_src.clone(),
            name: default_src,
        }));
    }
    Ok(devices.into_iter().next())
}

/// Parses `pactl list sinks` output into system loopback `AudioDevice` entries (`<name>.monitor`).
pub fn parse_pactl_sinks(text: &str) -> Vec<AudioDevice> {
    parse_pactl_blocks(text)
        .into_iter()
        .map(|(name, desc)| AudioDevice {
            id: format!("{name}.monitor"),
            name: if desc.is_empty() { name } else { desc },
        })
        .collect()
}

/// Parses `pactl list sources` output into microphone `AudioDevice` entries (skipping `.monitor` nodes).
pub fn parse_pactl_microphones(text: &str) -> Vec<AudioDevice> {
    parse_pactl_blocks(text)
        .into_iter()
        .filter(|(name, _)| !name.ends_with(".monitor"))
        .map(|(name, desc)| AudioDevice {
            id: name.clone(),
            name: if desc.is_empty() { name } else { desc },
        })
        .collect()
}

/// Extracts a trimmed default device name from `pactl get-default-sink` / `get-default-source`.
pub fn parse_pactl_default_name(text: &str) -> Option<String> {
    let name = text.lines().next()?.trim();
    if name.is_empty() || name == "@DEFAULT_SINK@" || name == "@DEFAULT_SOURCE@" {
        None
    } else {
        Some(name.to_string())
    }
}

fn parse_pactl_blocks(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_desc: Option<String> = None;

    let flush = |out: &mut Vec<(String, String)>,
                 name: &mut Option<String>,
                 desc: &mut Option<String>| {
        if let Some(n) = name.take() {
            out.push((n, desc.take().unwrap_or_default()));
        } else {
            *desc = None;
        }
    };

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if (raw_line.starts_with("Sink #") || raw_line.starts_with("Source #"))
            && trimmed.contains('#')
        {
            flush(&mut out, &mut current_name, &mut current_desc);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Name:") {
            let val = rest.trim();
            if !val.is_empty() && current_name.is_none() {
                current_name = Some(val.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("Description:") {
            let val = rest.trim();
            if !val.is_empty() && current_desc.is_none() {
                current_desc = Some(val.to_string());
            }
        }
    }
    flush(&mut out, &mut current_name, &mut current_desc);
    out
}

fn run_command_stdout(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

/// Fallback native PipeWire registry probe when `pactl` is not installed.
fn list_pipewire_nodes_by_class(target_class: &str) -> Vec<AudioDevice> {
    let target_class = target_class.to_string();
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("sharex-pw-enum".into())
        .spawn(move || {
            // Returning without an answer closes the channel, which stands for no devices.
            pipewire::init();
            let Ok(main_loop) = MainLoopRc::new(None) else { return };
            let Ok(context) = ContextRc::new(&main_loop, None) else { return };
            let Ok(core) = context.connect_rc(None) else { return };
            let Ok(registry) = core.get_registry_rc() else { return };

            let found: Arc<Mutex<Vec<AudioDevice>>> = Arc::new(Mutex::new(Vec::new()));
            let found_cb = Arc::clone(&found);
            let _reg_listener = registry
                .add_listener_local()
                .global(move |global| {
                    if global.type_ != pipewire::types::ObjectType::Node {
                        return;
                    }
                    let Some(props) = global.props else {
                        return;
                    };
                    if props.get("media.class") != Some(target_class.as_str()) {
                        return;
                    }
                    let Some(node_name) = props.get("node.name") else {
                        return;
                    };
                    let desc = props
                        .get("node.description")
                        .or_else(|| props.get("node.nick"))
                        .unwrap_or(node_name);
                    if let Ok(mut list) = found_cb.lock() {
                        list.push(AudioDevice {
                            id: node_name.to_string(),
                            name: desc.to_string(),
                        });
                    }
                })
                .register();

            let pending = core.sync(0).ok();
            let loop_quit = main_loop.clone();
            let _core_listener = core
                .add_listener_local()
                .done(move |_id, seq| {
                    if pending.is_some_and(|p| p == seq) {
                        loop_quit.quit();
                    }
                })
                .register();

            if pending.is_some() {
                main_loop.run();
            }
            let list = found.lock().map(|g| g.clone()).unwrap_or_default();
            let _ = tx.send(list);
        });

    rx.recv_timeout(Duration::from_millis(800)).unwrap_or_default()
}

/// The sound an [`AudioCaptureStream`] records.
#[derive(Clone)]
pub struct AudioRequest {
    /// The mixer's source it goes to.
    pub source_index: usize,
    /// What a sink plays, instead of what a microphone hears.
    pub is_system_loopback: bool,
    /// The default device when there is none.
    pub device_id: Option<String>,
    pub gain: f32,
}

/// Active audio capture stream handle feeding [`AudioMixer`].
pub struct AudioCaptureStream {
    stop_flag: Arc<AtomicBool>,
    pw_quit: Option<pipewire::channel::Sender<()>>,
    /// The `parec` fallback, until its reader has stopped and reaped it: [`Self::stop`] kills it so a reader blocked on
    /// a stalled `parec` returns.
    parec: Option<Arc<Mutex<Option<Child>>>>,
    worker: Option<JoinHandle<()>>,
}

impl AudioCaptureStream {
    /// Starts capturing a Linux audio stream (system loopback or microphone) into `mixer`.
    ///
    /// Tries native PipeWire first and falls back to `parec` if PipeWire fails to attach.
    pub fn start(request: AudioRequest, mixer: Arc<AudioMixer>) -> Result<Self> {
        Self::start_pipewire(request.clone(), Arc::clone(&mixer)).or_else(|pw_err| {
            log::debug!("PipeWire audio stream failed ({pw_err:#}); trying parec fallback");
            Self::start_parec(request, mixer)
                .with_context(|| format!("PipeWire audio capture failed ({pw_err:#}) and parec fallback also failed"))
        })
    }

    fn start_pipewire(request: AudioRequest, mixer: Arc<AudioMixer>) -> Result<Self> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stop_flag);
        let (pw_quit, pw_quit_rx) = pipewire::channel::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();

        let worker = thread::Builder::new()
            .name(format!("sharex-pw-audio-{}", request.source_index))
            .spawn(move || {
                let ready = StreamReady::new(ready_tx);
                if let Err(err) = run_pipewire_audio_loop(request, mixer, stop, pw_quit_rx, &ready) {
                    ready.answer(Err(err));
                }
            })
            .context("spawning PipeWire audio thread")?;

        // Stopped by its `Drop` when the stream doesn't start.
        let stream = Self {
            stop_flag,
            pw_quit: Some(pw_quit),
            parec: None,
            worker: Some(worker),
        };
        // A Bluetooth headset takes a few seconds to turn its microphone on.
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(started) => started.map(|()| stream),
            Err(_) => bail!("Timed out waiting for PipeWire audio stream to start"),
        }
    }

    fn start_parec(request: AudioRequest, mixer: Arc<AudioMixer>) -> Result<Self> {
        let AudioRequest { source_index, is_system_loopback, device_id, gain } = request;
        let resolved_device = match device_id {
            Some(id) => Some(id),
            None if is_system_loopback => default_system_audio_device()?.map(|d| d.id),
            None => default_microphone()?.map(|d| d.id),
        };

        let mut cmd = Command::new("parec");
        cmd.args([
            "--format=float32le",
            "--rate=48000",
            "--channels=2",
            "--raw",
            "--latency-msec=20",
        ]);
        if let Some(dev) = resolved_device {
            cmd.arg(format!("--device={dev}"));
        }
        let mut child: Child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("spawning parec audio capture fallback")?;

        let mut stdout = child
            .stdout
            .take()
            .context("parec stdout pipe unavailable")?;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_flag);
        let parec = Arc::new(Mutex::new(Some(child)));
        let worker_parec = Arc::clone(&parec);

        let worker = thread::Builder::new()
            .name(format!("sharex-parec-{source_index}"))
            .spawn(move || {
                // 20 ms chunks = 960 stereo f32 frames = 7680 bytes
                const CHUNK_FRAMES: usize = 960;
                let mut raw = vec![0u8; CHUNK_FRAMES * AudioMixer::CHANNELS * 4];
                let mut samples = vec![0.0f32; CHUNK_FRAMES * AudioMixer::CHANNELS];
                let mut first = true;

                while !worker_stop.load(Ordering::Acquire) {
                    if stdout.read_exact(&mut raw).is_err() {
                        break;
                    }
                    let (raw_chunks, _) = raw.as_chunks::<4>();
                    for (dst, &src) in samples.iter_mut().zip(raw_chunks) {
                        *dst = f32::from_le_bytes(src);
                    }
                    mixer.write(
                        source_index,
                        RecordingClock::now_ns().saturating_sub(AudioMixer::frames_to_ns(CHUNK_FRAMES as i64)),
                        CHUNK_FRAMES,
                        &samples,
                        gain,
                        first,
                    );
                    first = false;
                }
                if let Some(mut child) = worker_parec.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            })
            .context("spawning parec reader thread")?;

        Ok(Self {
            stop_flag,
            pw_quit: None,
            parec: Some(parec),
            worker: Some(worker),
        })
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(tx) = self.pw_quit.take() {
            let _ = tx.send(());
        }
        if let Some(parec) = self.parec.take()
            && let Some(child) = parec.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
        {
            let _ = child.kill();
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

/// Records `request` with PipeWire until `quit_rx` hears of the stop. `ready` is told once the stream runs, or why it failed.
fn run_pipewire_audio_loop(
    request: AudioRequest,
    mixer: Arc<AudioMixer>,
    stop: Arc<AtomicBool>,
    quit_rx: pipewire::channel::Receiver<()>,
    ready: &StreamReady,
) -> Result<()> {
    let AudioRequest { source_index, is_system_loopback, device_id, gain } = request;
    pipewire::init();
    let main_loop = MainLoopRc::new(None).context("Failed to create PipeWire main loop")?;
    let context = ContextRc::new(&main_loop, None).context("Failed to create PipeWire context")?;
    let core = context.connect_rc(None).context("Failed to connect to PipeWire daemon")?;

    let mut props = properties! {
        *MEDIA_TYPE => "Audio",
        *MEDIA_CATEGORY => "Capture",
        *MEDIA_ROLE => "Screen",
        // Small blocks, so that they come in time for the mixer.
        "node.latency" => "480/48000",
    };
    if is_system_loopback {
        props.insert(*STREAM_CAPTURE_SINK, "true");
    }
    if let Some(ref dev) = device_id {
        let target = if is_system_loopback {
            dev.strip_suffix(".monitor").unwrap_or(dev)
        } else {
            dev.as_str()
        };
        if !target.is_empty() {
            props.insert("target.object", target);
        }
    }

    let stream_name = if is_system_loopback { "ShareX System Audio" } else { "ShareX Microphone" };
    let stream = StreamRc::new(core, stream_name, props).context("Failed to create PipeWire audio stream")?;

    let mut audio_info = AudioInfoRaw::new();
    audio_info.set_format(AudioFormat::F32LE);
    audio_info.set_rate(AudioMixer::SAMPLE_RATE);
    audio_info.set_channels(AudioMixer::CHANNELS as u32);

    let obj = pipewire::spa::pod::Object {
        type_: pipewire::spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: audio_info.into(),
    };
    let (values, _) = PodSerializer::serialize(
        Cursor::new(Vec::new()),
        &pipewire::spa::pod::Value::Object(obj),
    )
    .map_err(|_| anyhow!("Failed to serialize PipeWire audio format"))?;
    let values = values.into_inner();
    let pod = Pod::from_bytes(&values).context("Invalid PipeWire audio format pod")?;

    let first_packet = AtomicBool::new(true);
    let ready = ready.clone();
    let loop_err = main_loop.clone();

    let _listener = stream
        .add_local_listener::<()>()
        .state_changed(move |_, _, _old, new| match new {
            StreamState::Streaming | StreamState::Paused => ready.answer(Ok(())),
            StreamState::Error(msg) => {
                ready.answer(Err(anyhow!("PipeWire stream error: {msg}")));
                loop_err.quit();
            }
            _ => {}
        })
        .process(move |stream, _| {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let datas = buffer.datas_mut();
            if datas.is_empty() {
                return;
            }
            let chunk = datas[0].chunk();
            let offset = chunk.offset() as usize;
            let size = chunk.size() as usize;
            let Some(raw) = datas[0].data() else {
                return;
            };
            if offset >= raw.len() || size == 0 {
                return;
            }
            let end = (offset + size).min(raw.len());
            let bytes = &raw[offset..end];
            let sample_count = bytes.len() / 4;
            let frames = sample_count / AudioMixer::CHANNELS;
            if frames == 0 {
                return;
            }
            let (chunks, _) = bytes[..frames * AudioMixer::CHANNELS * 4].as_chunks::<4>();
            let samples: Vec<f32> = chunks.iter().map(|&chunk| f32::from_le_bytes(chunk)).collect();
            let ts_ns = RecordingClock::now_ns().saturating_sub(AudioMixer::frames_to_ns(frames as i64));
            let is_first = first_packet.swap(false, Ordering::AcqRel);
            mixer.write(source_index, ts_ns, frames, &samples, gain, is_first);
        })
        .register()
        .context("Failed to register PipeWire listener")?;

    let mut params = [pod];
    stream
        .connect(
            Direction::Input,
            None,
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
            &mut params,
        )
        .context("PipeWire audio stream connect failed")?;

    let loop_quit = main_loop.clone();
    let _quit_watch = quit_rx.attach(main_loop.loop_(), move |_| {
        loop_quit.quit();
    });

    main_loop.run();
    let _ = stream.disconnect();
    Ok(())
}

impl Drop for AudioCaptureStream {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pactl_sinks_into_monitor_devices() {
        let sample = "\
Sink #60
\tState: SUSPENDED
\tName: alsa_output.pci-0000_04_00.3.HiFi__Speaker__sink
\tDescription: Apple Audio Device Internal Speakers
\tDriver: PipeWire

Sink #61
\tState: RUNNING
\tName: alsa_output.pci-0000_04_00.3.HiFi__Headphones__sink
\tDescription: Apple Audio Device Headphones
";
        let sinks = parse_pactl_sinks(sample);
        assert_eq!(sinks.len(), 2);
        assert_eq!(
            sinks[0],
            AudioDevice {
                id: "alsa_output.pci-0000_04_00.3.HiFi__Speaker__sink.monitor".into(),
                name: "Apple Audio Device Internal Speakers".into(),
            }
        );
        assert_eq!(
            sinks[1],
            AudioDevice {
                id: "alsa_output.pci-0000_04_00.3.HiFi__Headphones__sink.monitor".into(),
                name: "Apple Audio Device Headphones".into(),
            }
        );
    }

    #[test]
    fn parses_pactl_sources_filtering_out_monitors() {
        let sample = "\
Source #60
\tName: alsa_output.pci-0000_04_00.3.HiFi__Speaker__sink.monitor
\tDescription: Monitor of Speakers

Source #63
\tName: alsa_input.pci-0000_04_00.3.HiFi__Mic__source
\tDescription: Built-in Microphone
";
        let mics = parse_pactl_microphones(sample);
        assert_eq!(
            mics,
            vec![AudioDevice {
                id: "alsa_input.pci-0000_04_00.3.HiFi__Mic__source".into(),
                name: "Built-in Microphone".into(),
            }]
        );
    }

    #[test]
    fn parses_pactl_default_name_safely() {
        assert_eq!(
            parse_pactl_default_name("alsa_output.speakers\n"),
            Some("alsa_output.speakers".into())
        );
        assert_eq!(parse_pactl_default_name("  \n"), None);
        assert_eq!(parse_pactl_default_name("@DEFAULT_SINK@\n"), None);
    }
}
