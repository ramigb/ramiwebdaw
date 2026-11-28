//! The real [`PluginBackend`]: VST3 through the `vst3-host` crate.
//!
//! Every plugin is created, edited, saved and destroyed on ONE dedicated
//! thread that also runs the plugin windows' message loop — VST3 (and
//! JUCE plugins above all) expect one "main" thread for all of that.
//! The audio thread only ever calls [`PluginProcessor::process`].

use std::cell::RefCell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use rdaw_core::PluginInfo;
use rdaw_engine::{PluginClock, PluginNote, PluginProcessor, MIX_CHUNK_FRAMES};
use vst3_host::audio::BusAudioBuffers;
use vst3_host::midi::{MidiChannel, MidiEvent};
use vst3_host::plugin::{ProcessMode, TransportPosition};
use vst3_host::window::PluginWindow;
use vst3_host::{Plugin, Vst3Host};

use crate::plugins::{HostParam, HostedPlugin, PluginBackend};

/// The argument that turns this executable into a one-plugin probe.
const PROBE_ARG: &str = "--vst3-probe";
/// Marks the probe's answer among whatever the plugin prints.
const PROBE_MARK: &str = "RDAW-VST3:";
/// One plugin's share of a scan.
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a load waits for the plugin thread.
const LOAD_TIMEOUT: Duration = Duration::from_secs(60);
/// How long any other call waits. Short: a plugin showing its own file
/// dialog holds the thread, and the caller holds the dispatcher.
const CALL_TIMEOUT: Duration = Duration::from_secs(3);
/// The wait gave up; the call itself still runs later.
const NO_ANSWER: &str = "the plugin did not answer";
/// Window and host-request service interval.
const TICK: Duration = Duration::from_millis(15);

/// When this process was started as a scan probe, answer and exit. Call
/// first thing in `main`.
pub fn run_probe_if_requested() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|a| a != PROBE_ARG) {
        return;
    }
    let found = args
        .next()
        .ok_or(())
        .and_then(|path| vst3_host::get_detailed_plugin_info(Path::new(&path)).map_err(|_| ()));
    let Ok(d) = found else {
        std::process::exit(1);
    };
    // shortcut: a file with several plugins and no moduleinfo.json (Waves
    // shells) gets the first one's category for all of them.
    let instrument = |uid: &str| {
        let subs = d
            .module_info
            .iter()
            .flat_map(|m| &m.classes)
            .find(|c| c.class_id.eq_ignore_ascii_case(uid))
            .map(|c| c.sub_categories.join("|"));
        subs.unwrap_or_else(|| d.info.category.clone())
            .contains("Instrument")
    };
    let infos: Vec<PluginInfo> = d
        .classes
        .iter()
        .filter(|c| c.category.contains("Audio Module Class"))
        .map(|c| PluginInfo {
            uid: c.class_id.to_uppercase(),
            name: c.name.clone(),
            vendor: d.factory.vendor.clone(),
            instrument: instrument(&c.class_id),
        })
        .collect();
    println!(
        "\n{PROBE_MARK}{}",
        serde_json::to_string(&infos).unwrap_or_default()
    );
    // Skip plugin teardown: some crash in it, and the answer is out.
    std::process::exit(0);
}

type Job = Box<dyn FnOnce() + Send>;

thread_local! {
    /// The plugin thread's own list: live plugins and open windows.
    static LIVE: RefCell<Vec<(Weak<Shared>, Option<PluginWindow>)>> =
        const { RefCell::new(Vec::new()) };
}

fn plugin_thread() -> &'static Sender<Job> {
    static TX: OnceLock<Sender<Job>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("rdaw-plugins".into())
            .spawn(move || {
                #[cfg(windows)]
                // SAFETY: once, on this thread, before any plugin loads.
                unsafe {
                    winapi::um::ole2::OleInitialize(std::ptr::null_mut());
                }
                loop {
                    match rx.recv_timeout(TICK) {
                        Ok(job) => {
                            // A panic in one call must not end the thread
                            // every other plugin depends on.
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    pump_messages();
                    service();
                }
            })
            .expect("spawn the plugin thread");
        tx
    })
}

/// Run `f` on the plugin thread and wait up to `timeout` for its answer
/// (it still runs later when the wait gives up).
fn on_plugin_thread<R: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> R + Send + 'static,
) -> Result<R, String> {
    let (tx, rx) = channel();
    let job: Job = Box::new(move || {
        let _ = tx.send(f());
    });
    plugin_thread()
        .send(job)
        .map_err(|_| "the plugin thread stopped".to_string())?;
    rx.recv_timeout(timeout).map_err(|_| NO_ANSWER.to_string())
}

#[cfg(windows)]
fn pump_messages() {
    use winapi::um::winuser::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE};
    // SAFETY: the standard message loop on the thread owning the windows.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(not(windows))]
fn pump_messages() {}

/// One tick: window events, closed windows, plugin requests and edits.
fn service() {
    // Taken out while servicing: a plugin may re-enter this thread.
    let mut live = LIVE.with(|l| std::mem::take(&mut *l.borrow_mut()));
    live.retain_mut(|(weak, window)| {
        let Some(shared) = weak.upgrade() else {
            return false;
        };
        if let Some(w) = window {
            let _ = w.service_platform_events();
            if w.closed_by_user() {
                *window = None;
                // Some edits (a loaded sample library) report nothing.
                shared.edited.store(true, Ordering::Release);
            }
        }
        if let Ok(mut p) = shared.plugin.try_lock() {
            let _ = p.service_host_requests();
            let _ = p.get_parameter_changes();
            if !p.take_parameter_edits().is_empty() {
                shared.edited.store(true, Ordering::Release);
            }
        }
        true
    });
    LIVE.with(|l| l.borrow_mut().append(&mut live));
}

struct Shared {
    plugin: Arc<Mutex<Plugin>>,
    edited: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Plugin> {
        self.plugin.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Audio-thread-only state; its mutex is never contended.
struct Voice {
    buffers: BusAudioBuffers,
    held: HeldNotes,
    tempo: f64,
    playing: bool,
}

/// Frames left per sounding key — turns notes with a length into
/// on/off events, so no note can hang.
struct HeldNotes([Option<u64>; 128]);

/// `(offset, is_on, key, velocity)`; sorts offs before ons.
type NoteEvent = (u32, bool, u8, u8);
const EVENTS_MAX: usize = 512;
/// Most PC-keyboard notes queued for one block (a ten-finger chord
/// plus spares); pushes past it are dropped. Fixed capacity, so the
/// audio thread's drain never frees or grows the queue.
const AUDITION_MAX: usize = 16;

impl HeldNotes {
    /// Fill `out` with this block's events in time order.
    fn block(
        &mut self,
        notes: &[PluginNote],
        panic: bool,
        frames: usize,
        out: &mut [NoteEvent; EVENTS_MAX],
    ) -> usize {
        let mut n = 0;
        let mut push = |e: NoteEvent| {
            if n < EVENTS_MAX {
                out[n] = e;
                n += 1;
            }
        };
        if panic {
            for (key, left) in self.0.iter_mut().enumerate() {
                if left.take().is_some() {
                    push((0, false, key as u8, 0));
                }
            }
        }
        for note in notes {
            let key = note.key.min(127);
            let slot = &mut self.0[usize::from(key)];
            if let Some(left) = slot.take() {
                push((left.min(u64::from(note.offset)) as u32, false, key, 0));
            }
            let vel = (note.vel.clamp(0.0, 1.0) * 127.0).round().max(1.0) as u8;
            push((note.offset, true, key, vel));
            *slot = Some(u64::from(note.offset) + note.len);
        }
        for (key, left) in self.0.iter_mut().enumerate() {
            match *left {
                Some(l) if l < frames as u64 => {
                    push((l as u32, false, key as u8, 0));
                    *left = None;
                }
                Some(l) => *left = Some(l - frames as u64),
                None => {}
            }
        }
        out[..n].sort_unstable();
        n
    }
}

struct Vst3Plugin {
    shared: Option<Arc<Shared>>,
    /// Writable params: `(id, name, default)`, read once at load.
    params: Vec<(u32, String, f64)>,
    has_window: bool,
    name: String,
    sample_rate: f64,
    voice: Mutex<Voice>,
    /// PC-keyboard notes waiting for the next block — several, so a
    /// chord pressed inside one block keeps every note.
    audition: Mutex<Vec<PluginNote>>,
}

impl std::fmt::Debug for Vst3Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Vst3Plugin({})", self.name)
    }
}

impl Vst3Plugin {
    fn shared(&self) -> Arc<Shared> {
        Arc::clone(self.shared.as_ref().expect("only Drop takes it"))
    }
}

impl Drop for Vst3Plugin {
    /// Teardown belongs on the plugin thread: window first, then plugin.
    fn drop(&mut self) {
        let Some(shared) = self.shared.take() else {
            return;
        };
        let _ = plugin_thread().send(Box::new(move || {
            LIVE.with(|l| {
                l.borrow_mut()
                    .retain(|(w, _)| w.as_ptr() != Arc::as_ptr(&shared))
            });
            drop(shared);
        }));
    }
}

impl PluginProcessor for Vst3Plugin {
    // shortcut: try-lock instead of a lock-free split. A control call
    // (opening a window, saving) costs this plugin a block of passthrough.
    // No plugin delay compensation, extra output buses are ignored, and
    // per-note detune and automation do not reach plugins.
    fn process(&self, buf: &mut [f32], notes: &[PluginNote], panic: bool, clock: PluginClock) {
        let Some(shared) = &self.shared else { return };
        let Ok(mut voice) = self.voice.try_lock() else {
            return;
        };
        let mut tries = 0;
        let mut plugin = loop {
            match shared.plugin.try_lock() {
                Ok(p) => break p,
                Err(_) if tries < 200 => {
                    tries += 1;
                    std::hint::spin_loop();
                }
                Err(_) => return,
            }
        };
        let frames = (buf.len() / 2).min(MIX_CHUNK_FRAMES);
        let Voice {
            buffers,
            held,
            tempo,
            playing,
        } = &mut *voice;

        let mut list = [PluginNote::default(); 128 + AUDITION_MAX];
        let mut count = notes.len().min(128);
        list[..count].copy_from_slice(&notes[..count]);
        // `drain` never allocates; a busy lock leaves the notes for the next block.
        if let Ok(mut queued) = self.audition.try_lock() {
            for note in queued.drain(..) {
                list[count] = note;
                count += 1;
            }
        }
        let mut events = [(0, false, 0, 0); EVENTS_MAX];
        let n = held.block(&list[..count], panic, frames, &mut events);
        for &(offset, on, note, velocity) in &events[..n] {
            let channel = MidiChannel::Ch1;
            let event = if on {
                MidiEvent::NoteOn {
                    channel,
                    note,
                    velocity,
                }
            } else {
                MidiEvent::NoteOff {
                    channel,
                    note,
                    velocity,
                }
            };
            let _ = plugin.send_midi_event_at(event, offset as i32);
        }
        if *tempo != clock.tempo_bpm {
            *tempo = clock.tempo_bpm;
            let _ = plugin.set_tempo(clock.tempo_bpm);
        }
        if *playing != clock.playing {
            *playing = clock.playing;
            let _ = plugin.set_playing(clock.playing);
        }
        let _ = plugin.set_transport_position(TransportPosition {
            samples: clock.frame as i64,
            quarter_notes: clock.frame as f64 / self.sample_rate * clock.tempo_bpm / 60.0,
        });

        // Within the capacity allocated at load, so never allocates.
        for bus in buffers.inputs.iter_mut().chain(&mut buffers.outputs) {
            for ch in &mut bus.channels {
                ch.resize(frames, 0.0);
            }
        }
        if let Some(bus) = buffers.inputs.first_mut() {
            let mono = bus.channels.len() == 1;
            for (c, ch) in bus.channels.iter_mut().take(2).enumerate() {
                for (s, f) in ch.iter_mut().zip(buf.chunks_exact(2)) {
                    *s = if mono { (f[0] + f[1]) * 0.5 } else { f[c] };
                }
            }
        }
        if plugin.process_bus_audio(buffers).is_err() {
            return;
        }
        let Some(out) = buffers.outputs.first().filter(|b| !b.channels.is_empty()) else {
            return;
        };
        let right = usize::from(out.channels.len() > 1);
        for (i, f) in buf.chunks_exact_mut(2).take(frames).enumerate() {
            for (d, v) in f
                .iter_mut()
                .zip([out.channels[0][i], out.channels[right][i]])
            {
                *d = if v.is_finite() { v } else { 0.0 };
            }
        }
    }
}

impl HostedPlugin for Vst3Plugin {
    fn params(
        &self,
        filter: &str,
        ids: &[u32],
        offset: usize,
        max: usize,
    ) -> (Vec<HostParam>, usize) {
        let filter = filter.to_lowercase();
        let hits: Vec<_> = self
            .params
            .iter()
            .filter(|(id, name, _)| {
                (ids.is_empty() || ids.contains(id)) && name.to_lowercase().contains(&filter)
            })
            .cloned()
            .collect();
        let total = hits.len();
        let shared = self.shared();
        let list = on_plugin_thread(CALL_TIMEOUT, move || {
            hits.into_iter()
                .skip(offset)
                .take(max)
                .map(|(id, name, default)| {
                    // Locked per param, so audio gets in between.
                    let p = shared.lock();
                    let value = p.get_parameter(id).unwrap_or(default);
                    HostParam {
                        id: id.to_string(),
                        name,
                        value,
                        display: p.format_parameter(id, value).unwrap_or_default(),
                        default,
                    }
                })
                .collect()
        });
        (list.unwrap_or_default(), total)
    }

    fn has_param(&self, id: u32) -> bool {
        self.params.iter().any(|(p, _, _)| *p == id)
    }

    fn set_params(&self, values: &[(u32, f64)]) {
        // Ids from the doc are untrusted: only ones the plugin declared.
        let values: Vec<(u32, f64)> = values
            .iter()
            .copied()
            .filter(|(id, _)| self.has_param(*id))
            .collect();
        if values.is_empty() {
            return;
        }
        let shared = self.shared();
        let _ = on_plugin_thread(CALL_TIMEOUT, move || {
            let mut p = shared.lock();
            for (id, v) in values {
                let _ = p.set_parameter(id, v);
            }
        });
    }

    fn save_state(&self) -> Result<Vec<u8>, String> {
        let shared = self.shared();
        let saved = on_plugin_thread(CALL_TIMEOUT, move || {
            shared.lock().save_state().map_err(|e| e.to_string())
        });
        if saved.is_err() {
            // Busy, not broken: the edit is still unsaved, so try again.
            self.shared().edited.store(true, Ordering::Release);
        }
        saved?
    }

    fn load_state(&self, state: &[u8]) -> Result<(), String> {
        let (shared, state) = (self.shared(), state.to_vec());
        on_plugin_thread(CALL_TIMEOUT, move || {
            shared.lock().load_state(&state).map_err(|e| e.to_string())
        })?
    }

    fn take_edited(&self) -> bool {
        self.shared().edited.swap(false, Ordering::AcqRel)
    }

    fn has_window(&self) -> bool {
        self.has_window
    }

    fn open_window(&self) -> Result<(), String> {
        let shared = self.shared();
        // Big plugins (FM8, Kontakt) take seconds to draw their window.
        // A slow window is still coming: only a real failure is an error.
        let opened = on_plugin_thread(CALL_TIMEOUT, move || {
            let open = LIVE.with(|l| {
                l.borrow().iter().any(|(w, win)| {
                    w.as_ptr() == Arc::as_ptr(&shared)
                        && win.as_ref().is_some_and(PluginWindow::is_open)
                })
            });
            if open {
                return Ok(());
            }
            let mut window = PluginWindow::new(Arc::clone(&shared.plugin));
            window.open().map_err(|e| e.to_string())?;
            LIVE.with(|l| {
                for (w, slot) in l.borrow_mut().iter_mut() {
                    if w.as_ptr() == Arc::as_ptr(&shared) {
                        *slot = Some(window);
                        break;
                    }
                }
            });
            Ok(())
        });
        match opened {
            Err(e) if e == NO_ANSWER => Ok(()),
            other => other?,
        }
    }

    fn audition(&self, note: PluginNote) {
        let mut queued = self.audition.lock().unwrap_or_else(|p| p.into_inner());
        if queued.len() < AUDITION_MAX {
            queued.push(note);
        }
    }
}

/// See the module docs.
pub struct Vst3Backend;

impl PluginBackend for Vst3Backend {
    fn load(
        &self,
        path: &Path,
        uid: &str,
        sample_rate: u32,
        offline: bool,
    ) -> Result<Arc<dyn HostedPlugin>, String> {
        let (path, uid) = (path.to_path_buf(), uid.to_string());
        on_plugin_thread(LOAD_TIMEOUT, move || {
            load(&path, &uid, sample_rate, offline)
        })?
        .map(|p| Arc::new(p) as Arc<dyn HostedPlugin>)
    }

    fn files(&self) -> Vec<PathBuf> {
        let dirs = vst3_host::discovery::scan_standard_paths();
        vst3_host::discovery::scan_directories(&dirs).unwrap_or_default()
    }

    fn probe(&self, path: &Path) -> Result<Vec<PluginInfo>, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        probe_with(&exe, path)
    }
}

/// Run `exe` as the probe for `path`, killing it at [`PROBE_TIMEOUT`].
pub fn probe_with(exe: &Path, path: &Path) -> Result<Vec<PluginInfo>, String> {
    let mut cmd = Command::new(exe);
    cmd.arg(PROBE_ARG)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut pipe = child.stdout.take().ok_or("no probe output")?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = pipe.read_to_end(&mut out);
        out
    });
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out".into());
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if !status.success() {
        return Err(format!("probe failed ({status})"));
    }
    let out = reader.join().unwrap_or_default();
    String::from_utf8_lossy(&out)
        .lines()
        .find_map(|l| l.strip_prefix(PROBE_MARK))
        .and_then(|j| serde_json::from_str(j).ok())
        .ok_or_else(|| "no answer from the probe".into())
}

/// On the plugin thread: load and start one plugin.
fn load(path: &Path, uid: &str, rate: u32, offline: bool) -> Result<Vst3Plugin, String> {
    let e = |e: vst3_host::Error| e.to_string();
    let mut host = Vst3Host::builder()
        .sample_rate(f64::from(rate))
        .block_size(MIX_CHUNK_FRAMES)
        .build()
        .map_err(e)?;
    let mut plugin = host.load_plugin_class(path, uid).map_err(e)?;
    if offline {
        plugin.set_process_mode(ProcessMode::Offline).map_err(e)?;
    }
    let buffers = plugin
        .create_bus_audio_buffers(MIX_CHUNK_FRAMES)
        .map_err(e)?;
    let params = plugin
        .get_parameters()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.is_read_only)
        .map(|p| (p.id, p.name, p.default))
        .collect();
    plugin.start_processing().map_err(e)?;
    let (name, has_window) = (plugin.info().name.clone(), plugin.has_editor());
    let shared = Arc::new(Shared {
        plugin: Arc::new(Mutex::new(plugin)),
        edited: AtomicBool::new(false),
    });
    LIVE.with(|l| l.borrow_mut().push((Arc::downgrade(&shared), None)));
    Ok(Vst3Plugin {
        shared: Some(shared),
        params,
        has_window,
        name,
        sample_rate: f64::from(rate),
        voice: Mutex::new(Voice {
            buffers,
            held: HeldNotes([None; 128]),
            tempo: 0.0,
            playing: false,
        }),
        audition: Mutex::new(Vec::with_capacity(AUDITION_MAX)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(h: &mut HeldNotes, notes: &[PluginNote], panic: bool) -> Vec<NoteEvent> {
        let mut out = [(0, false, 0, 0); EVENTS_MAX];
        let n = h.block(notes, panic, 100, &mut out);
        out[..n].to_vec()
    }

    fn note(offset: u32, len: u64, key: u8) -> PluginNote {
        PluginNote {
            offset,
            len,
            key,
            vel: 1.0,
        }
    }

    #[test]
    fn every_note_on_gets_its_off_even_across_blocks() {
        let mut h = HeldNotes([None; 128]);
        // 10..60 ends in this block, 20..150 in the next.
        let ev = run(&mut h, &[note(10, 50, 60), note(20, 130, 64)], false);
        assert_eq!(
            ev,
            [(10, true, 60, 127), (20, true, 64, 127), (60, false, 60, 0)]
        );
        assert_eq!(run(&mut h, &[], false), [(50, false, 64, 0)]);
        assert!(run(&mut h, &[], false).is_empty());
        // A note ending exactly on the block edge goes off in the next.
        assert_eq!(run(&mut h, &[note(0, 100, 1)], false).len(), 1);
        assert_eq!(run(&mut h, &[], false), [(0, false, 1, 0)]);
    }

    #[test]
    fn retrigger_and_panic_never_leave_a_note_hanging() {
        let mut h = HeldNotes([None; 128]);
        run(&mut h, &[note(0, 5000, 60)], false);
        let ev = run(&mut h, &[note(30, 5000, 60)], false);
        assert_eq!(ev, [(30, false, 60, 0), (30, true, 60, 127)]);
        assert_eq!(run(&mut h, &[], true), [(0, false, 60, 0)]);
        assert!(run(&mut h, &[], true).is_empty());
    }
}
