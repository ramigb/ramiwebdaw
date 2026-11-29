# Sound sculpting: shape our sound to match a real one

**Status:** idea, step 1 briefed (`docs/tasks/gemini-sound-sculpt.md`). Rami + Claude, 2026-11-29.

## The idea
Treat sound as raw material, not as ML input. Take one note from a recording (say a piano C), measure what it is made of,
and rebuild it from our own parts. No ML: plain, deterministic DSP that an agent can read and edit.

A single note is four layers:
1. **Pitch** (f0). C4 ≈ 261.6 Hz.
2. **Colour**: a stack of sine partials near k·f0. Real instruments are often *stretched* (piano partials run sharp),
   so each partial gets its own measured frequency, not exact k·f0.
3. **Time shape**: every partial has its own envelope. High partials of a piano die fast, low ones ring.
   One envelope for everything is why plain synths sound fake.
4. **Noise**: hammer thump, bow scratch, breath. Modelled as a noise envelope per frequency band, never as raw samples.

## Three ways to shape the clay
- **A. Copy it (resynthesis, SMS-style).** ~64 partial tracks + band noise. Near-identical at the original pitch.
  Proven tech (Synclavier, Kawai K5, Alchemy, Harmor). This is step 1.
- **B. Teach our synth (search).** First guess Osmium knobs from the measurements (brightness → cutoff, decay → envelope,
  stretch → FM), then refine by render → score → nudge (evolution-style search). Gives a normal, playable patch.
- **C. Steal the attack.** Ears recognise an instrument mostly by its first ~30 ms. Splice the real attack onto the
  resynthesised body (what Roland's D-50 did in 1987).

## The ruler (shared by A, B, C and the agent)
One number for "how close is this to the target": multi-resolution log-magnitude STFT distance at matched loudness,
plus guards (clipping, NaN, DC). A result that trips a guard counts as failed.

## Steps
1. Analyse one note, render it back at the original pitch, score it with the ruler. One command, one clip-menu button. (briefed)
2. Play it at other pitches: a new playable instrument whose model lives in the doc. Keep the body's resonance curve
   (spectral envelope) fixed while the pitch moves, so it never sounds like a chipmunk. Add the attack splice (C).
3. Sculpting UI: a picture of the partials you can paint on, morph between two sounds, stretch only the decay.
4. B: fit Osmium knobs to a target with the ruler.

Related: `docs/ideas/agentic-synth.md` lists partials + residual resynthesis as its step 2; this is that, made concrete.
