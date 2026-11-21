# Handoff (end of cycle 22)
Current milestone: M7 "Recording + audio editing + analysis".
M7 done-when: 1/4 fully pass (analysis truth: onsets ±5 ms, YIN ±10 cents (worst 0.36), LUFS ±0.5, BPM ±1). "2 takes" passes at core level (land_recording twice → 1 clip, 2 takes) but not yet through a real recorder. Hero 2 + "fake-input recording at the right tick" not built.
Done this cycle: C-145 (pitch YIN + key), C-146 (normalize_clips, strip_silence, delete_range no-ripple, split/trim fade fixes, core→analysis dep), C-147 (analyze_audio in core; render_and_analyze = core Query intercepted in headless dispatch.rs, offline render), C-148 (set_track_arm/monitor, set_active_take, start/stop_recording transport, pub Core::land_recording + take stack), C-150 parts 1+2 (Playlist gain/fades + Normalize/Strip silence, fake.ts), C-29 (parity lint vitest).
Next 3 (C-154 is the only cargo card; pair it with one UI card):
- C-154 M7-7b engine recorder (rtrb ring → writer thread → WAV) + fake input; headless start/stop_recording → Core::land_recording(track, start_tick, wav). Test: fake input lands at the right tick; record twice → 2 takes end to end.
- C-151 M7-10 UI arm/monitor/R/latency (commands exist except latency → do arm/monitor/R now, latency after C-149) OR C-150 part 3 take picker (set_active_take exists now). Both vitest only.
- C-149 latency offset + calibration (after C-154: subtract offset from start_tick before land_recording).
Then C-152 hero 2 (scripted plan via real headless: strip_silence + normalize on a tone-burst WAV; check peaks -1 ±0.1 via analyze_audio, fades ≥ 5 ms) and C-153 milestones-check M7.
Gotchas:
- Take stack rule: a take stacks only if the recording covers the clip START (start_tick ≤ clip.start < rec_end); mid-clip punch-in → new clip (decisions.md).
- TransportState is no longer Copy (RecordingState); set_transport preserves `recording`.
- ui/scripts/gen-types.mjs now dedupes interfaces shared by Command+Query (TickRange). If a shared struct ever DIFFERS between schemas, only the first is kept.
- fake.ts normalize/strip are deterministic stand-ins (no samples): normalize sets gain = target, strip = nothing silent.
- render_and_analyze has no moment/branch args yet (architecture.md:121): needs a low card before M7 critic or M10.
- Devin can't redirect to target/; orchestrator re-verifies. After every command change: cargo fmt --all, bash scripts/gen-schema.sh, check.sh (~10 min).
Open non-M7 cards (not blocking): C-121/C-140 (med), C-123/C-141 (low), older M1–M5 med/low.
