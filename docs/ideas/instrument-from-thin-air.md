# Instrument from thin air

**Status:** idea + MVP experiment (branch `claude/thin-air-mvp`). Rami + Claude, 2026-12-01.
Grew out of the "Instrument Performance Engine" prompt by Layla (Rami's personalized GPT harness); this note replaces it as the plan.

## The bet
Rami asks Suno for "a Balkan beat" and Suno picks the instrument and the playing style from its training data.
Our bet: today's frontier LLMs already **know enough about instruments and playing styles** to build an instrument
and play it well, **if they get the right tools**. Humans bring taste and steering. Agents do the mechanical work.

Suno learned from audio, so it *produces* audio. An LLM never heard a sound but knows a lot *about* sound in words and
numbers (violin bridge hill near 2–3 kHz, vibrato ~5–7 Hz starting late on long notes, Balkan clarinet scooping up
into notes, 7/8 and 9/8 meters). The gap is tools that turn that knowledge into sound, and ears that check it.

## Realism lives in the player more than the sound
An instrument has three layers:
1. **Body:** what one note sounds like (GM sample, sculpted `ResynthModel`, Osmium recipe).
2. **Player:** how it is played: vibrato, scoops, falls, swells, note joins, timing, ornaments.
3. **Room:** the wooden body and the space around it (a Pandora effect).

Samples are frozen recordings, so the player layer is where most realism is won or lost. Parametric bodies
(`ResynthModel` partials) can take the player's curves *inside* a note (louder → brighter), samples cannot.

## Tools the agent needs (in its own language: music + physics)
1. **Style / performance score:** notes plus per-note gestures (bend curve, vibrato, expression curve, timing,
   ornaments written as notes). The agent is the player; the engine only manifests it. Later: style rules the agent
   writes once and applies to any phrase.
2. **Instrument spec:** exciter (bow, pluck, reed, hammer), resonator, body resonances, noise, range, compiled by
   engines *we* vetted. The agent never writes raw DSP (agentic-synth verdict).
3. **Ears that check the agent's own claims:** the agent states what it intends ("vibrato 6 Hz, 25 cents, from
   200 ms"); measurement answers yes/no. The agent cannot hear, but it can verify its intent.
4. **Optional anchor:** a GM note or a user clip, sculpted, for when knowledge alone is not close enough.

**The human:** A/B picks, words ("more breathy"), humming the phrasing (`hum_to_notes`), dropping a reference clip.
Taste flows into the taste profile. Every try is an alternative on the stack (explore, don't edit).

## Why it beats a black box
Explainable (every sound has a readable spec), editable (change one thing without re-rolling), deterministic and owned.

## How we prove it (the listening test)
Blind, loudness-matched, on the listening-test site. Example round, "Balkan clarinet phrase":
- A: GM clarinet, played flat (plain grid, plain velocity).
- B: same GM clarinet, played from the agent's performance score.
- C (later): the agent's own instrument (spec-built body), same score.
If listeners pick B/C as more real, the bet holds, in public. Doubles as the gamified listening test.

## MVP (this branch)
- `crates/engine/examples/perform.rs`: generic renderer. Reads a performance score JSON, drives the bundled GM font
  through rustysynth with dense pitch bend (RPN bend range ±12) + CC11 expression in 64-frame blocks, one MIDI
  channel per sounding note (MPE-style, so gestures never leak into other notes). `--flat` strips gestures and
  ornament notes for the fair baseline. Output LUFS-matched WAVs. No style knowledge in Rust: it all lives in the JSON.
- Claude (this session, no nested LLM calls) writes the score from its own knowledge.
- A small pitch tracker checks the gestures really appear (vibrato rate/depth, note centres in tune) and that two
  renders are byte-identical.
- Rami listens blind first. Site publishing needs a push = separate OK.
- Deferred: condition C (agent-built body), style rules, live input.

## MVP results (Rami, blind, loudness-matched, 2026-12-01)
Scores Claude wrote are in `docs/ideas/thin-air/` (render with `cargo run -p rdaw-engine --example perform -- <score> <out.wav> [--flat]`).
- Balkan clarinet (D hijaz, 7/8): agent-played beat flat GM, "waaaay more expressive and natural".
- Clarinet v1 vs v2 (slurs everywhere + fingered ornaments): a tie; Rami went back and forth. Polish sits near the hearing limit.
- Violin lament: agent-played won ("flat feels mechanical even with the vibrato"). Some slides/switches still off.
- Nylon guitar fingerpicking: agent-played won "in so many ways". Some pitch moves too hasty (hammer-ons or vibrato).

Lessons:
- Big gestures (dynamics, rubato, ringing, swells) win clearly; small polish needs ABX, not one pick.
- Ornaments as bends inside the note, never as extra attacked notes (a separate grace note sounded like a hiccup).
- Slur only where the instrument really slurs (one bow, hammer-ons); slurring everything flattened the clarinet.
- Pitch-track the flat sample first: GM violin has baked vibrato (~6 Hz, 15–20 cents), so adding more stacks.
- Slurring bends one sample to the next pitch, inheriting its tuning error (violin samples are off by up to ±15 cents).

## Body, round 1 (Claude, 2026-12-01, waiting for Rami's blind pick)
First "clip C": a clarinet body Claude wrote from knowledge, no samples. `docs/ideas/thin-air/body_clarinet.py`
writes a `ResynthModel` (24 partials, octave-band breath noise) for the app's own Resynth engine, so it is a spec
compiled by a vetted engine, never agent DSP:
- odd harmonics strong, even ones weak below ~1.5 kHz (closed cylindrical bore), in each partial's `gain`, so the
  pattern moves with the played note;
- a smooth body curve (flat to ~1.2 kHz, then about −12 dB/octave) in the envelope peaks, so formant preservation
  keeps it fixed across pitches;
- upper partials enter later than the fundamental, a small breath burst on the onset, then a soft breath floor.

Render: `cargo run -p rdaw-engine --example perform -- docs/ideas/thin-air/balkan_clarinet.json body.wav --app --body=docs/ideas/thin-air/body_clarinet.json`
(without `--body`: the same score through GM clarinet). One change only: same score, same gestures, same loudness.
Checks: two renders byte-identical; sustained notes within 3.7 cents (GM: 7.1). Mean harmonic profile (dB re f0, h1–h10):
body `0 −26 −9 −35 −17 −28 −24 −29 −30 −34`, GM `0 −26 −7 −21 −13 −37 −23 −30 −27 −31`, so the knowledge-written
spectrum lands close to a real sampled clarinet.
Known limits: partials are perfectly steady (no breath turbulence inside a note), and louder does not get brighter
(`expr` is plain gain in Resynth). Those are the next levers if it loses. Onsets: no high-frequency click beyond GM (first 5 ms vs 20–60 ms later: +2.1 dB median, GM +1.0), but slower (10–90 % rise 88 ms median, GM 40 ms): 16 evenly spaced envelope points over 1.6 s cannot draw a 20–40 ms attack; that needs an engine change (attack time in the model).
Result: _pending Rami's blind pick (round_body)._

## Before it becomes a product feature
- Parity: the score/gestures become `Command`s in `crates/core` (per-note gesture fields, a track "player" setting),
  so UI, agent and MCP get them together.
- GM notes are rendered one per note and cached (`crates/engine/src/gm.rs` `render_note`); gestures must join the
  cache key, or the renderer must stream.
- Connected notes (slurs, slides) and live input (no knowledge of the next note) need their own design.

## Open questions
- Baked-in vibrato: the JNS-GM clarinet has none, except a small wobble on low D4 (~8 cents at 3.5 Hz, MVP tracker).
  Check each new preset before adding vibrato on top.
- Rules vs per-note scores: how much should the agent write by hand vs as reusable style rules?
