# Blind Late-Snare Timing Calibration (2AFC)

**Want to help?** `hear` tells agents whether a late snare is audible, using a
threshold from published studies. This test checks that threshold on real
people and our own sounds. You listen to pairs of short clips and pick the one
where the snare is late. It takes about 2 minutes per condition. Then you send
us the results file. Thank you!

**Take it in your browser:** https://ramigb.github.io/ramiwebdaw/listening-test/
(headphones, a quiet room, about 2 minutes per condition). The page says how
to send your results.

The rest of this file is for developers who want to regenerate the clips.

Generates loudness-matched (±0.1 LUFS) 2-bar stereo clips directly from
RamiWebDAW's offline engine and runs a double-blind 2AFC listening test in your
browser to measure your empirical human timing JND and compare it with `hear`.

## How to run (~8 minutes per condition, headphones recommended)

1. Generate the WAV stimuli and manifest:

   ```bash
   cargo run -p rdaw-headless --example gen_abx_timing -- site/listening-test/stimuli
   ```

2. Serve this folder locally and open it in your browser:

   ```bash
   python3 -m http.server 8099 --directory site
   ```

   Open `http://127.0.0.1:8099/listening-test/` in your browser.

3. Run **Condition 1** (Hats + Snare, 90 BPM — Friberg & Sundberg calibration
   anchor) and **Condition 2** (Full Boom-Bap Groove, 90 BPM — Astra's
   late-snare test), then click **Download Results JSON**.

4. Send us the file(s): [open a GitHub issue](https://github.com/ramigb/ramiwebdaw/issues/new?title=Timing%20test%20results) named
   "Timing test results", attach the JSON, and say which headphones you used.
   The file includes the listener name you typed, and the issue is public, so
   use a nickname.
