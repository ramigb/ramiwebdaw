//! C-196: `Mixer::track_order` validity is decided once — inside
//! `set_track_order`, off the audio thread — instead of by a
//! per-sub-chunk check in the render path. Only an exact permutation
//! of `0..tracks` is adopted (any size — the >64-track case used to
//! fall back to a sum/sum-of-squares cross-check a duplicate-carrying
//! order could fool); anything else renders ascending index order,
//! byte-identical to the old fallback.

use std::sync::Arc;

use rdaw_engine::{render_offline, BusStrip, EngineProject, Event, FadeCurve, Mixer};

const SR: u32 = 48_000;
/// Voice level on a flagged bus — exactly representable, so summing
/// it in any bus order lands bit-identical.
const LEVEL: f32 = 0.25;

/// A unity strip: fader 1.0, center pan, no sends, no inserts.
fn strip() -> BusStrip {
    BusStrip {
        gain: 1.0,
        gain_l: 1.0,
        gain_r: 1.0,
        prev_gain: 1.0,
        prev_gain_l: 1.0,
        prev_gain_r: 1.0,
        sends: Vec::new(),
        fx: Vec::new(),
        mute: false,
        lanes: Vec::new(),
    }
}

/// A `frames`-long buffer of constant `LEVEL`.
fn dc_buffer(frames: usize) -> Arc<[f32]> {
    vec![LEVEL; frames].into()
}

/// One one-shot voice at frame 0 on `bus` playing the whole buffer.
fn dc_event(bus: u32, len: u32) -> Event {
    Event {
        tick: 0,
        frame: 0,
        sample: 0,
        gain: 1.0,
        pan_l: 1.0,
        pan_r: 1.0,
        rate: 1.0,
        start: 0,
        end: len,
        attack: 0,
        decay: 0,
        sustain: 1.0,
        release: 0,
        choke: 0,
        group_scope: 0,
        off_frame: None,
        chase: false,
        fade_in: 0,
        fade_out: 0,
        fade_curve: FadeCurve::Linear,
        bus,
    }
}

/// A hand-built project: `n_tracks` track buses + master, one DC
/// voice on each bus in `sounding`. `order`, when given, is offered
/// to `Mixer::set_track_order`.
fn project_with(n_tracks: u32, sounding: &[u32], order: Option<Vec<u32>>) -> EngineProject {
    let len = SR as usize;
    let mut buses = vec![strip(); n_tracks as usize];
    buses.push(strip()); // master
    let mut mixer = Mixer::default();
    mixer.buses = buses;
    mixer.tracks = n_tracks;
    if let Some(order) = order {
        mixer.set_track_order(order);
    }
    EngineProject {
        tempo_bpm: 120.0,
        sample_rate: SR,
        samples_per_tick: 25.0,
        events: sounding
            .iter()
            .map(|&bus| dc_event(bus, len as u32))
            .collect(),
        synth_events: Vec::new(),
        resynth_events: Vec::new(),
        resynth_patches: Vec::new(),
        plugin_events: Vec::new(),
        plugin_instruments: Vec::new(),
        audio_events: Vec::new(),
        synth_patches: Vec::new(),
        samples: vec![dc_buffer(len)],
        loop_region: None,
        metronome_enabled: false,
        metronome_click: 0,
        metronome_accent_click: 0,
        monitors: Vec::new(),
        mixer,
        synth_track_patches: vec![None; n_tracks as usize],
    }
}

fn peak(out: &[f32]) -> f32 {
    out.iter().map(|s| s.abs()).fold(0.0f32, f32::max)
}

/// Over 64 tracks: an order carrying duplicates {0,4,5} → {1,2,6} —
/// same sum AND same sum of squares as `0..70`, so the retired
/// cross-check would have accepted it — is refused at set time, and
/// the mixer falls back to index order exactly like a `None` order
/// does.
#[test]
fn bad_order_over_64_tracks_falls_back() {
    const N: u32 = 70;
    // Identity with {0,4,5} replaced by {1,2,6}: sums 9 → 9, squares
    // 41 → 41 — the old s1/s2 checksum accepts this non-permutation.
    let mut fake: Vec<u32> = (0..N).collect();
    fake[0] = 1;
    fake[4] = 2;
    fake[5] = 6;
    let s1: u128 = fake.iter().map(|&b| u128::from(b)).sum();
    let s2: u128 = fake.iter().map(|&b| u128::from(b) * u128::from(b)).sum();
    let n = u128::from(N);
    assert_eq!(s1, n * (n - 1) / 2, "fixture must fool the old sum check");
    assert_eq!(
        s2,
        n * (n - 1) * (2 * n - 1) / 6,
        "fixture must fool the old sum-of-squares check"
    );

    let bad = project_with(N, &[0], Some(fake));
    assert!(
        bad.mixer.track_order().is_none(),
        "a duplicate order must be refused at set time, >64 tracks included"
    );

    // Only bus 0 sounds — a bus the fake order never lists, so the
    // old code would have dropped its signal entirely.
    let fallback = project_with(N, &[0], None);
    let bad_out = render_offline(&bad, SR, 4_800, 512);
    let ref_out = render_offline(&fallback, SR, 4_800, 512);
    assert!(
        peak(&bad_out) > 0.2,
        "bus 0's voice must reach master under the index-order fallback"
    );
    assert_eq!(
        bad_out, ref_out,
        "a refused order must render byte-identical to the index-order fallback"
    );
}

/// Over 64 tracks: a real permutation (the reversed range) is adopted —
/// `Some` — and renders every flagged bus.
#[test]
fn permutation_over_64_tracks_is_adopted() {
    const N: u32 = 70;
    let reversed: Vec<u32> = (0..N).rev().collect();
    let ordered = project_with(N, &[0, N - 1], Some(reversed));
    assert_eq!(
        ordered.mixer.track_order(),
        Some((0..N).rev().collect::<Vec<u32>>().as_slice()),
        "an exact permutation must be adopted at any size"
    );

    // Bus 0 and bus 69 both sound: 2 × 0.25 sums to exactly 0.5 in
    // either render order, so the adopted render is bit-identical to
    // the fallback's.
    let fallback = project_with(N, &[0, N - 1], None);
    let out = render_offline(&ordered, SR, 4_800, 512);
    let ref_out = render_offline(&fallback, SR, 4_800, 512);
    assert_eq!(out, ref_out);
    assert!(
        (peak(&out) - 2.0 * LEVEL).abs() < 1e-6,
        "both flagged buses must reach master (peak {})",
        peak(&out)
    );
}

/// Small graphs keep the old behaviour exactly: a duplicate order is
/// refused to `None`, a permutation is adopted.
#[test]
fn small_orders_validate_too() {
    let mut dup = project_with(3, &[0], None);
    dup.mixer.set_track_order(vec![0, 0, 1]);
    assert!(dup.mixer.track_order().is_none());

    let mut short = project_with(3, &[0], None);
    short.mixer.set_track_order(vec![0, 1]);
    assert!(short.mixer.track_order().is_none());

    let mut out_of_range = project_with(3, &[0], None);
    out_of_range.mixer.set_track_order(vec![0, 1, 3]);
    assert!(out_of_range.mixer.track_order().is_none());

    let mut perm = project_with(3, &[0], None);
    perm.mixer.set_track_order(vec![2, 0, 1]);
    assert_eq!(perm.mixer.track_order(), Some([2, 0, 1].as_slice()));
}
