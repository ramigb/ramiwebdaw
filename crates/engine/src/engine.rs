//! The real-time engine: plays an `EngineProject` block by block through
//! one allocation-free `Engine::process`.
//!
//! Real-time rules for `process`: no allocation, no locks, no I/O, no
//! logging. All events and sample buffers are precomputed by
//! [`crate::compile`]; voices index into the project's buffer table, so
//! `process` never clones or drops an `Arc`.

use std::sync::Arc;

use crate::compile::EngineProject;

/// Fixed voice pool size. Retriggering a pad always spawns a new voice
/// (one-shots overlap, no choke); when the pool is full the oldest voice
/// is stolen.
const MAX_VOICES: usize = 64;

/// One playing (or scheduled-to-start) one-shot.
///
/// `buffer` indexes `EngineProject::samples` rather than holding an `Arc`:
/// the voice table is a plain fixed array and `process` never performs an
/// `Arc` clone/drop. Safe while voices are killed on `set_project` —
/// see the shortcut note there for the future lock-free swap.
#[derive(Debug, Default, Clone)]
struct Voice {
    active: bool,
    /// Frames of silence left before the sample starts (block-internal
    /// event offset — this is what makes scheduling sample-accurate).
    delay: u32,
    /// Index into `EngineProject::samples`.
    buffer: u32,
    /// Read position inside the buffer (integer: kit plays at native rate).
    pos: u32,
    gain: f32,
    /// Monotonically increasing trigger stamp; lowest is stolen first.
    seq: u64,
}

/// Plays one `EngineProject` into interleaved stereo f32, block by block.
///
/// Not `Send`-safe by contract yet: `set_project`/`set_playhead` are plain
/// setters meant to be called on the same thread that runs `process` (or
/// behind whatever synchronization the host adds). The lock-free atomic
/// swap lands with the live output card.
pub struct Engine {
    /// Output sample rate — informational today; scheduling uses
    /// `EngineProject::samples_per_tick` and buffers play at native rate.
    /// shortcut: no resampling. The kit is 48 kHz; when `sample_rate` differs
    /// the buffers still play 1:1 (pitch/tempo shift). Add `rubato`
    /// resampling when non-48 kHz output must be sample-correct (C-37).
    sample_rate: u32,
    project: Option<Arc<EngineProject>>,
    playing: bool,
    /// Absolute playhead position in output frames — the single source of
    /// truth for scheduling (advances by exactly `out.len()/2` per block).
    playhead_frame: u64,
    /// Last tick passed to `set_playhead`; the position only while no
    /// project is loaded (with a project, ticks derive from the frame).
    playhead_tick: u64,
    /// Next event index to consider in `project.events` (sorted by frame).
    /// Maintained incrementally; re-seeded by binary search only in
    /// `set_playhead`/`set_project`.
    cursor: usize,
    voices: [Voice; MAX_VOICES],
    /// Next trigger stamp.
    seq: u64,
}

impl Engine {
    /// A stopped engine with no project, playhead at tick 0.
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            project: None,
            playing: false,
            playhead_frame: 0,
            playhead_tick: 0,
            cursor: 0,
            voices: std::array::from_fn(|_| Voice::default()),
            seq: 0,
        }
    }

    /// Swap the compiled project. Keeps the current playhead frame if a
    /// project was already loaded (the timeline is continuous), otherwise
    /// maps the last requested tick through the new tempo. Voices are
    /// killed and the event cursor re-seeks.
    ///
    /// shortcut: plain assignment; call it between `process` blocks.
    /// The real path (C-36/C-37) must swap the `Arc` atomically and retire
    /// the old project off the audio thread so deallocation never happens
    /// inside `process`.
    pub fn set_project(&mut self, project: Arc<EngineProject>) {
        let had_project = self.project.is_some();
        if !had_project {
            self.playhead_frame = project.tick_to_frame(self.playhead_tick);
        }
        self.project = Some(project);
        self.seek_cursor();
        self.kill_voices();
    }

    /// Start playback at the current playhead.
    pub fn play(&mut self) {
        self.playing = true;
    }

    /// Stop playback and silence all voices. The playhead stays put;
    /// `play` resumes from here.
    pub fn stop(&mut self) {
        self.playing = false;
        self.kill_voices();
    }

    /// Move the playhead to `tick` (PPQ 960). Voices are killed — a locate
    /// flushes sounding one-shots like a DAW transport seek.
    pub fn set_playhead(&mut self, tick: u64) {
        self.playhead_tick = tick;
        if let Some(project) = &self.project {
            self.playhead_frame = project.tick_to_frame(tick);
            self.seek_cursor();
        }
        self.kill_voices();
    }

    /// Current playhead position in ticks (PPQ 960).
    pub fn playhead_ticks(&self) -> u64 {
        match &self.project {
            Some(project) => project.frame_to_tick(self.playhead_frame),
            None => self.playhead_tick,
        }
    }

    /// Whether the transport is rolling.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Output sample rate passed to [`Engine::new`].
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Render one block into `out` (interleaved stereo f32,
    /// `out.len() = frames * 2`). Always fills `out` completely: silence
    /// when stopped or when no project is loaded.
    ///
    /// Allocation-free: the event cursor advances monotonically over the
    /// pre-sorted events, voices are a fixed pool, and buffers are read
    /// through the project's table — nothing allocates, locks, or logs.
    pub fn process(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        if !self.playing {
            return;
        }
        let Some(project) = self.project.as_ref().map(Arc::clone) else {
            return;
        };
        let frames = out.len() / 2;
        if frames == 0 {
            return;
        }

        let block_start = self.playhead_frame;
        let block_end = block_start + frames as u64;
        let events = &project.events[..];

        // Start every event landing inside this block. Events before
        // block_start cannot remain (the cursor only moves forward), but
        // the frame check is free so we guard anyway.
        while self.cursor < events.len() && events[self.cursor].frame < block_end {
            let event = &events[self.cursor];
            if event.frame >= block_start {
                self.trigger(event.sample, event.gain, (event.frame - block_start) as u32);
            }
            self.cursor += 1;
        }

        for stereo in out[..frames * 2].chunks_exact_mut(2) {
            for voice in &mut self.voices {
                if !voice.active {
                    continue;
                }
                if voice.delay > 0 {
                    voice.delay -= 1;
                    continue;
                }
                let Some(buffer) = project.samples.get(voice.buffer as usize) else {
                    voice.active = false;
                    continue;
                };
                if voice.pos as usize >= buffer.len() {
                    voice.active = false;
                    continue;
                }
                let s = buffer[voice.pos as usize] * voice.gain;
                stereo[0] += s;
                stereo[1] += s;
                voice.pos += 1;
            }
        }

        self.playhead_frame = block_end;
        self.playhead_tick = project.frame_to_tick(block_end);
    }

    /// Fire a one-shot `delay` frames into the current block. Uses a free
    /// slot, else steals the oldest voice.
    fn trigger(&mut self, buffer: u32, gain: f32, delay: u32) {
        let index = self.voices.iter().position(|v| !v.active).or_else(|| {
            self.voices
                .iter()
                .enumerate()
                .min_by_key(|(_, v)| v.seq)
                .map(|(i, _)| i)
        });
        let Some(index) = index else {
            return;
        };
        self.voices[index] = Voice {
            active: true,
            delay,
            buffer,
            pos: 0,
            gain,
            seq: self.seq,
        };
        self.seq += 1;
    }

    /// Re-seed the event cursor to the first event at or after the
    /// playhead. Binary search — only called on seek/swap, never per block.
    fn seek_cursor(&mut self) {
        self.cursor = match &self.project {
            Some(project) => project
                .events
                .partition_point(|e| e.frame < self.playhead_frame),
            None => 0,
        };
    }

    fn kill_voices(&mut self) {
        for voice in &mut self.voices {
            voice.active = false;
        }
    }
}

/// Offline render: a fresh `Engine` plays `project` from tick 0 for
/// `frames` output frames, in `block_frames`-sized `process` calls —
/// the exact same code path as live playback, so it is deterministic and
/// independent of `block_frames`. Returns interleaved stereo f32
/// (`frames * 2` samples).
///
/// `project` should have been compiled at `sample_rate`
/// ([`crate::compile`]); a mismatch shifts event times. `block_frames`
/// of 0 is treated as 1.
pub fn render_offline(
    project: &EngineProject,
    sample_rate: u32,
    frames: usize,
    block_frames: usize,
) -> Vec<f32> {
    let mut engine = Engine::new(sample_rate);
    engine.set_project(Arc::new(project.clone()));
    engine.play();
    let mut out = vec![0.0f32; frames * 2];
    let block = block_frames.max(1);
    let mut done = 0;
    while done < frames {
        let n = (frames - done).min(block);
        engine.process(&mut out[done * 2..(done + n) * 2]);
        done += n;
    }
    out
}
