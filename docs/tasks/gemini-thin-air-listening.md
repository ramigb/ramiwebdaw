# Task: public "agent or flat?" listening test on the site

- **Agent:** Gemini · **Branch:** `gemini/thin-air-listening` from `claude/player-2` · **Folder:** `../ramiwebdaw-gemini-thin-air-listening`
- **Status:** done by Claude on `main` (2026-12-01, Rami asked; Gemini not needed). Screenshots: `docs/screenshots/thin-air-desktop.png`, `thin-air-phone.png`. Test: `node site/thin-air/logic.test.cjs`.

## Why
Rami's bet: today's models can play instruments like a musician when given the right tools. In blind tests he picked
the agent-played clip 3 times out of 3 (Balkan clarinet, violin, nylon guitar). A public test lets anyone check that.
Read `docs/ideas/instrument-from-thin-air.md` (method + results) first.

## What to build
- Stimuli: render each score in `docs/ideas/thin-air/` (`balkan_clarinet.json`, `violin.json`, `guitar.json`) twice
  with `cargo run -p rdaw-engine --example perform -- <score> <out.wav> [--flat]`. Flat = same notes, no performance.
  The example already loudness-matches to −20 LUFS; check both clips of a pair are equal length (pad with silence).
  Encode to MP3 192 kbps with `ffmpeg` (installed) so the repo stays small; keep a script that regenerates them
  (`site/thin-air/README.md` with the exact commands).
- Page `site/thin-air/index.html` (plain HTML/JS like `site/listening-test/`, reuse its look and `site/style.css`):
  per instrument, clips "A" and "B" in a random order per visitor, the question "Which one sounds played by a
  musician?", then reveal. After all three: the score (x/3) and the clips' story in two plain sentences.
  Optional result sharing the same way `site/listening-test/` does it (download JSON + GitHub issue link, nickname only).
- Link it from `site/index.html` in one short line near the agent section.
- Plain words for a non-musician; must work on a phone.

## Done when
- The page works served locally (`python3 -m http.server 8099 --directory site`): order is random, answers recorded,
  reveal and score correct. A Playwright or small JS test of the randomization + scoring logic.
- Screenshots (desktop and phone width) in the handoff.
- `scripts/check.sh --fast` passes. Do not push: publishing the site is Rami's call.

## Out of scope
- New scores or changes to the engine/scores. Collecting data on a server.
- `evals/`. Never run real-LLM evals.
