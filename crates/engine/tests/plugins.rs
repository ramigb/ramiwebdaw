//! Hosted plugins as the engine sees them, with fake processors.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rdaw_core::{default_effect, Core, EffectKind, Instrument, PluginRef, TrackKind};
use rdaw_engine::{compile, render_offline, PluginClock, PluginNote, PluginProcessor};

#[derive(Debug)]
struct Gain(f32);

impl PluginProcessor for Gain {
    fn process(&self, buf: &mut [f32], _: &[PluginNote], _: bool, _: PluginClock) {
        buf.iter_mut().for_each(|s| *s *= self.0);
    }
}

/// `(frames processed, (absolute frame, len, key) per note, panics)`.
type Log = (u64, Vec<(u64, u64, u8)>, usize);

#[derive(Debug, Default)]
struct Recorder(Mutex<Log>);

impl PluginProcessor for Recorder {
    fn process(&self, buf: &mut [f32], notes: &[PluginNote], panic: bool, clock: PluginClock) {
        let mut r = self.0.lock().unwrap();
        for n in notes {
            let at = clock.frame + u64::from(n.offset);
            r.1.push((at, n.len, n.key));
        }
        r.2 += usize::from(panic);
        r.0 += (buf.len() / 2) as u64;
    }
}

fn dispatch(core: &mut Core, cmd: serde_json::Value) -> serde_json::Value {
    let cmd = serde_json::from_value(cmd).unwrap();
    let origin = rdaw_core::Origin::User("t".into());
    core.dispatch(cmd, origin).unwrap().value
}

/// The default kit track, one bar, kick on the first step.
fn project_with_note() -> rdaw_core::Project {
    let mut core = Core::new();
    let track = core.project().tracks[0].id.clone();
    let p = dispatch(
        &mut core,
        serde_json::json!({"cmd":"create_pattern","args":{"track":track}}),
    );
    let pattern = p["pattern_id"].as_str().unwrap().to_string();
    for (key, start) in [(36, 0), (38, 960)] {
        dispatch(
            &mut core,
            serde_json::json!({"cmd":"add_notes","args":{"pattern":pattern,
                "notes":[{"key":key,"start":start,"len":480,"vel":1.0}]}}),
        );
    }
    dispatch(
        &mut core,
        serde_json::json!({"cmd":"add_pattern_clip","args":{"track":track,"pattern":pattern,"start":0}}),
    );
    core.project()
}

#[test]
fn plugin_effect_processes_and_an_unloaded_or_bypassed_one_passes_through() {
    let mut project = project_with_note();
    let dry = render_offline(&compile(&project, 48_000), 48_000, 9_600, 512);
    assert!(dry.iter().any(|s| s.abs() > 0.01));

    let mut fx = default_effect(EffectKind::Plugin, "p1");
    fx.plugin = Some(PluginRef::default());
    project.tracks[0].strip.fx.push(fx);
    // Not loaded on this machine: untouched audio.
    let ep = compile(&project, 48_000);
    assert_eq!(render_offline(&ep, 48_000, 9_600, 512), dry);

    let loaded: HashMap<String, Arc<dyn PluginProcessor>> =
        HashMap::from([("p1".to_string(), Arc::new(Gain(0.0)) as _)]);
    let mut ep = compile(&project, 48_000);
    ep.attach_plugins(&project, &loaded);
    let wet = render_offline(&ep, 48_000, 9_600, 512);
    assert!(wet.iter().all(|s| *s == 0.0));

    project.tracks[0].strip.fx[0].bypass = true;
    let mut ep = compile(&project, 48_000);
    ep.attach_plugins(&project, &loaded);
    assert_eq!(render_offline(&ep, 48_000, 9_600, 512), dry);
}

#[test]
fn plugin_instrument_gets_sample_accurate_notes_with_lengths() {
    let mut project = project_with_note();
    project.tempo_bpm = 120.0; // 25 frames per tick at 48 kHz
    project.tracks[0].kind = TrackKind::Instrument {
        instrument: Instrument::Plugin {
            plugin: PluginRef::default(),
            params: Default::default(),
        },
    };
    let id = project.tracks[0].id.clone();
    // Block sizes must not matter — one is larger than a mix chunk.
    for block in [64, 333, 10_000] {
        let rec = Arc::new(Recorder::default());
        let loaded: HashMap<String, Arc<dyn PluginProcessor>> =
            HashMap::from([(id.clone(), rec.clone() as _)]);
        let mut ep = compile(&project, 48_000);
        ep.attach_plugins(&project, &loaded);
        render_offline(&ep, 48_000, 48_000, block);
        let r = rec.0.lock().unwrap();
        assert_eq!(
            r.1,
            [(0, 12_000, 36), (24_000, 12_000, 38)],
            "block {block}"
        );
        assert_eq!(r.0, 48_000);
    }
}

#[test]
fn stop_and_seek_silence_plugin_instruments() {
    let mut project = project_with_note();
    project.tracks[0].kind = TrackKind::Instrument {
        instrument: Instrument::Plugin {
            plugin: PluginRef::default(),
            params: Default::default(),
        },
    };
    let rec = Arc::new(Recorder::default());
    let loaded: HashMap<String, Arc<dyn PluginProcessor>> =
        HashMap::from([(project.tracks[0].id.clone(), rec.clone() as _)]);
    let mut ep = compile(&project, 48_000);
    ep.attach_plugins(&project, &loaded);
    let mut engine = rdaw_engine::Engine::new(48_000);
    engine.set_project(Arc::new(ep));
    let mut out = vec![0.0; 1024];
    engine.play();
    engine.process(&mut out);
    assert_eq!(rec.0.lock().unwrap().2, 0);
    engine.stop();
    engine.process(&mut out);
    engine.process(&mut out);
    assert_eq!(rec.0.lock().unwrap().2, 1, "one panic per stop");
    engine.set_playhead(960);
    engine.process(&mut out);
    assert_eq!(rec.0.lock().unwrap().2, 2);
}
