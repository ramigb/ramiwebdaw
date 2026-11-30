//! Pandora's `playing` global follows the transport, so a program that
//! makes its own sound (hiss, crackle) can go quiet on stop.

use std::sync::Arc;

use rdaw_core::{default_effect, Core, EffectKind};
use rdaw_engine::{compile, Engine};

const SR: u32 = 48_000;

fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0, |m, s| m.max(s.abs()))
}

fn engine_with_master(source: &str) -> Engine {
    let mut project = Core::new_empty().project();
    let mut fx = default_effect(EffectKind::Pandora, "hiss");
    fx.pandora.as_mut().unwrap().source = source.to_string();
    project.master.fx.push(fx);
    let mut engine = Engine::new(SR);
    engine.set_project(Arc::new(compile(&project, SR)));
    engine
}

/// The bug: master effects run while stopped, so raw noise() keeps hissing.
#[test]
fn ungated_noise_hisses_while_stopped() {
    let mut engine = engine_with_master(
        r#"name "Hiss"; fn process(in_l, in_r) { out_l = in_l + noise() * 0.1; }"#,
    );
    let mut buf = vec![0.0f32; 4_800 * 2];
    engine.play();
    engine.process(&mut buf);
    engine.stop();
    engine.process(&mut buf);
    assert!(
        peak(&buf) > 0.01,
        "control: ungated noise sounds after stop"
    );
}

#[test]
fn noise_gated_by_playing_stops_with_transport() {
    let mut engine = engine_with_master(
        r#"
        name "Hiss";
        state gate = 0.0;
        fn process(in_l, in_r) {
            gate += 0.01 * (playing - gate);
            let n = noise() * 0.1 * gate;
            out_l = in_l + n;
            out_r = in_r + n;
        }
    "#,
    );
    let mut buf = vec![0.0f32; 4_800 * 2];

    engine.process(&mut buf);
    assert_eq!(peak(&buf), 0.0, "stopped before play: no hiss");

    engine.play();
    engine.process(&mut buf);
    assert!(peak(&buf) > 0.01, "playing: hiss on master");

    engine.stop();
    engine.process(&mut buf);
    let tail = &buf[buf.len() / 2..];
    assert!(
        peak(tail) < 1e-6,
        "stopped: hiss must fade out, got {}",
        peak(tail)
    );
}
