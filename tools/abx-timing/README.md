# Blind Late-Snare Timing Calibration (2AFC)

Generates loudness-matched (±0.1 LUFS) 2-bar stereo clips directly from
RamiWebDAW's offline engine and runs a double-blind 2AFC listening test in your
browser to measure your empirical human timing JND and compare it with `hear`.

## How to run (~8 minutes per condition, headphones recommended)

1. Generate the WAV stimuli and manifest:

   ```bash
   cargo run -p rdaw-headless --example gen_abx_timing -- tools/abx-timing/stimuli
   ```

2. Serve this folder locally and open it in your browser:

   ```bash
   python3 -m http.server 8099 --directory tools/abx-timing
   ```

   Open `http://127.0.0.1:8099` in your browser.

3. Run **Condition 1** (Hats + Snare, 90 BPM — Friberg & Sundberg calibration
   anchor) and **Condition 2** (Full Boom-Bap Groove, 90 BPM — Astra's
   late-snare test), then click **Download Results JSON**.
