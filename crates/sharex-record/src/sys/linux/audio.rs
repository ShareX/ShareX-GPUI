//! Native Linux audio enumeration and loopback/microphone capture (PipeWire + pactl/parec fallback).

use crate::{AudioDevice, AudioMixer, RecordingClock};
use anyhow::{Context, Result, bail};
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
    let handle = thread::Builder::new()
        .name("sharex-pw-enum".into())
        .spawn(move || {
            pipewire::init();
            let Ok(main_loop) = MainLoopRc::new(None) else {
                let _ = tx.send(Vec::new());
                return;
            };
            let Ok(context) = ContextRc::new(&main_loop, None) else {
                let _ = tx.send(Vec::new());
                return;
            };
            let Ok(core) = context.connect_rc(None) else {
                let _ = tx.send(Vec::new());
                return;
            };
            let Ok(registry) = core.get_registry_rc() else {
                let _ = tx.send(Vec::new());
                return;
            };

            let found: Arc<std::sync::Mutex<Vec<AudioDevice>>> =
                Arc::new(std::sync::Mutex::new(Vec::new()));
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

    let _ = handle;
    rx.recv_timeout(Duration::from_millis(800)).unwrap_or_default()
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
    pub fn start(
        source_index: usize,
        is_system_loopback: bool,
        device_id: Option<String>,
        gain: f32,
        mixer: Arc<AudioMixer>,
    ) -> Result<Self> {
        match Self::start_pipewire(
            source_index,
            is_system_loopback,
            device_id.clone(),
            gain,
            Arc::clone(&mixer),
        ) {
            Ok(stream) => Ok(stream),
            Err(pw_err) => {
                log::debug!("PipeWire audio stream failed ({pw_err:#}); trying parec fallback");
                Self::start_parec(source_index, is_system_loopback, device_id, gain, mixer)
                    .with_context(|| {
                        format!(
                            "PipeWire audio capture failed ({pw_err}) and parec fallback also failed"
                        )
                    })
            }
        }
    }

    fn start_pipewire(
        source_index: usize,
        is_system_loopback: bool,
        device_id: Option<String>,
        gain: f32,
        mixer: Arc<AudioMixer>,
    ) -> Result<Self> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_cb = Arc::clone(&stop_flag);
        let (pw_quit, pw_quit_rx) = pipewire::channel::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();

        let stream_name = if is_system_loopback {
            "ShareX System Audio"
        } else {
            "ShareX Microphone"
        };

        let worker = thread::Builder::new()
            .name(format!("sharex-pw-audio-{source_index}"))
            .spawn(move || {
                pipewire::init();
                let Ok(main_loop) = MainLoopRc::new(None) else {
                    let _ = ready_tx.send(Err(anyhow::anyhow!("Failed to create PipeWire main loop")));
                    return;
                };
                let Ok(context) = ContextRc::new(&main_loop, None) else {
                    let _ = ready_tx.send(Err(anyhow::anyhow!("Failed to create PipeWire context")));
                    return;
                };
                let Ok(core) = context.connect_rc(None) else {
                    let _ = ready_tx.send(Err(anyhow::anyhow!("Failed to connect to PipeWire daemon")));
                    return;
                };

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

                let Ok(stream) = StreamRc::new(core, stream_name, props) else {
                    let _ = ready_tx.send(Err(anyhow::anyhow!("Failed to create PipeWire audio stream")));
                    return;
                };

                let mut audio_info = AudioInfoRaw::new();
                audio_info.set_format(AudioFormat::F32LE);
                audio_info.set_rate(AudioMixer::SAMPLE_RATE);
                audio_info.set_channels(AudioMixer::CHANNELS as u32);

                let obj = pipewire::spa::pod::Object {
                    type_: pipewire::spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
                    id: ParamType::EnumFormat.as_raw(),
                    properties: audio_info.into(),
                };
                let Ok((values, _)) = PodSerializer::serialize(
                    Cursor::new(Vec::new()),
                    &pipewire::spa::pod::Value::Object(obj),
                ) else {
                    let _ = ready_tx.send(Err(anyhow::anyhow!("Failed to serialize PipeWire audio format")));
                    return;
                };
                let values = values.into_inner();
                let Some(pod) = Pod::from_bytes(&values) else {
                    let _ = ready_tx.send(Err(anyhow::anyhow!("Invalid PipeWire audio format pod")));
                    return;
                };

                let first_packet = AtomicBool::new(true);
                let ready_tx_state = Arc::new(std::sync::Mutex::new(Some(ready_tx)));
                let ready_tx_err = Arc::clone(&ready_tx_state);
                let ready_tx_cb = Arc::clone(&ready_tx_state);
                let loop_err = main_loop.clone();

                let listener_res = stream
                    .add_local_listener::<()>()
                    .state_changed(move |_, _, _old, new| match new {
                        StreamState::Streaming | StreamState::Paused => {
                            if let Ok(mut tx) = ready_tx_cb.lock()
                                && let Some(tx) = tx.take()
                            {
                                let _ = tx.send(Ok(()));
                            }
                        }
                        StreamState::Error(msg) => {
                            if let Ok(mut tx) = ready_tx_cb.lock()
                                && let Some(tx) = tx.take()
                            {
                                let _ = tx.send(Err(anyhow::anyhow!("PipeWire stream error: {msg}")));
                            }
                            loop_err.quit();
                        }
                        _ => {}
                    })
                    .process(move |stream, _| {
                        if stop_cb.load(Ordering::Relaxed) {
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
                        let mut samples = Vec::with_capacity(frames * AudioMixer::CHANNELS);
                        let (chunks, _) = bytes[..frames * AudioMixer::CHANNELS * 4].as_chunks::<4>();
                        for &chunk in chunks {
                            samples.push(f32::from_le_bytes(chunk));
                        }
                        let now_ns = RecordingClock::now_ns();
                        let duration_ns = ((frames as i64) * 1_000_000_000)
                            / (AudioMixer::SAMPLE_RATE as i64);
                        let ts_ns = now_ns.saturating_sub(duration_ns);
                        let is_first = first_packet.swap(false, Ordering::AcqRel);
                        mixer.write(source_index, ts_ns, frames, &samples, gain, is_first);
                    })
                    .register();

                let Ok(_listener) = listener_res else {
                    if let Ok(mut tx) = ready_tx_err.lock()
                        && let Some(tx) = tx.take()
                    {
                        let _ = tx.send(Err(anyhow::anyhow!("Failed to register PipeWire listener")));
                    }
                    return;
                };

                let mut params = [pod];
                if let Err(err) = stream.connect(
                    Direction::Input,
                    None,
                    StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
                    &mut params,
                ) {
                    if let Ok(mut tx) = ready_tx_err.lock()
                        && let Some(tx) = tx.take()
                    {
                        let _ = tx.send(Err(anyhow::anyhow!("PipeWire audio stream connect failed: {err}")));
                    }
                    return;
                }

                let loop_quit = main_loop.clone();
                let _quit_watch = pw_quit_rx.attach(main_loop.loop_(), move |_| {
                    loop_quit.quit();
                });

                main_loop.run();
                let _ = stream.disconnect();
            })
            .context("spawning PipeWire audio thread")?;

        match ready_rx.recv_timeout(Duration::from_millis(1200)) {
            Ok(Ok(())) => Ok(Self {
                stop_flag,
                pw_quit: Some(pw_quit),
                parec: None,
                worker: Some(worker),
            }),
            Ok(Err(err)) => {
                stop_flag.store(true, Ordering::Release);
                let _ = pw_quit.send(());
                let _ = worker.join();
                Err(err)
            }
            Err(_) => {
                stop_flag.store(true, Ordering::Release);
                let _ = pw_quit.send(());
                let _ = worker.join();
                bail!("Timed out waiting for PipeWire audio stream to start")
            }
        }
    }

    fn start_parec(
        source_index: usize,
        is_system_loopback: bool,
        device_id: Option<String>,
        gain: f32,
        mixer: Arc<AudioMixer>,
    ) -> Result<Self> {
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
                    let now_ns = RecordingClock::now_ns();
                    let duration_ns =
                        ((CHUNK_FRAMES as i64) * 1_000_000_000) / (AudioMixer::SAMPLE_RATE as i64);
                    mixer.write(
                        source_index,
                        now_ns.saturating_sub(duration_ns),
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
