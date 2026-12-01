//! A real plugin through the real host: set `RDAW_TEST_VST3` to a
//! `.vst3` effect path. Skipped (with a note) when unset.
#![cfg(feature = "vst3")]

use std::path::Path;

use rdaw_engine::PluginClock;
use rdaw_headless::plugins::PluginBackend;
use rdaw_headless::vst3::{probe_with, Vst3Backend};

#[test]
fn real_plugin_probes_loads_processes_and_restores() {
    let Ok(path) = std::env::var("RDAW_TEST_VST3") else {
        println!("warning: skipping, RDAW_TEST_VST3 is not set");
        return;
    };
    let path = Path::new(&path);
    let found = probe_with(Path::new(env!("CARGO_BIN_EXE_rdaw-headless")), path).unwrap();
    println!("{found:?}");
    let p = Vst3Backend
        .load(path, &found[0].uid, 48_000, false)
        .unwrap();
    let clock = PluginClock {
        tempo_bpm: 120.0,
        frame: 0,
        playing: true,
    };
    // Odd and full-size blocks, after one another.
    for frames in [37, 4096, 512] {
        let mut buf = vec![0.25f32; frames * 2];
        p.process(&mut buf, &[], false, clock);
        assert!(buf.iter().all(|s| s.is_finite()));
        println!("{frames}: {}", buf[frames]);
    }
    let (params, total) = p.params("", &[], 0, 64);
    println!("{total} params: {params:?}");
    let state = p.save_state().unwrap();
    if let Some(first) = params.first() {
        p.set_params(&[(first.id.parse().unwrap(), 0.1)]);
        let mut buf = vec![0.25f32; 1024];
        p.process(&mut buf, &[], false, clock);
        println!("after param: {}", buf[1000]);
        p.load_state(&state).unwrap();
        let back = p.params("", &[], 0, 64).0[0].value;
        assert!((back - first.value).abs() < 1e-6, "{back}");
    }
}

/// Supply a VST3 instrument with a sustained, pitched default patch (e.g. Serum).
#[test]
fn real_instrument_follows_a_performed_bend() {
    use rdaw_core::NotePerformance;
    use rdaw_engine::{perform::Gestures, PluginNote};

    let Ok(path) = std::env::var("RDAW_TEST_VST3_INSTRUMENT") else {
        println!("warning: skipping, RDAW_TEST_VST3_INSTRUMENT is not set");
        return;
    };
    let path = Path::new(&path);
    let instruments = probe_with(Path::new(env!("CARGO_BIN_EXE_rdaw-headless")), path).unwrap();
    let instrument = instruments
        .iter()
        .find(|p| p.instrument)
        .expect("instrument class");
    let rate = 48_000;
    let plugin = Vst3Backend
        .load(path, &instrument.uid, rate, false)
        .unwrap();
    let gestures = Gestures::new(
        Some(&NotePerformance {
            bend: vec![[0.0, 0.0], [200.0, 0.0], [300.0, 200.0]],
            ..Default::default()
        }),
        1000.0,
    )
    .unwrap();
    let note = PluginNote {
        offset: 0,
        len: u64::from(rate),
        key: 69,
        vel: 0.8,
        gestures: Some(&gestures),
    };
    let mut mono = Vec::new();
    for block in 0..94 {
        let mut buf = [0.0; 1024];
        let notes = if block == 0 {
            std::slice::from_ref(&note)
        } else {
            &[]
        };
        plugin.process(
            &mut buf,
            notes,
            false,
            PluginClock {
                tempo_bpm: 120.0,
                frame: block * 512,
                playing: true,
            },
        );
        mono.extend(buf.chunks_exact(2).map(|lr| lr[0]));
    }

    let before = rdaw_analysis::pitch(&mono[2400..9600], rate).expect("pitched attack");
    let after = rdaw_analysis::pitch(&mono[24_000..43_200], rate).expect("pitched sustain");
    let delta = 12.0 * (after.hz / before.hz).log2();
    println!(
        "{}: {:.1} Hz → {:.1} Hz",
        instrument.name, before.hz, after.hz
    );
    assert!(
        (delta - 2.0).abs() < 0.3,
        "expected two semitones, heard {delta:.2}"
    );
}
