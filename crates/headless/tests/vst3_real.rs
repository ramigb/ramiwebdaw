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
