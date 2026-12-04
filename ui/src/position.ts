/**
 * Playhead position formatting. The timeline runs at PPQ 960:
 * one bar is 3840 ticks, one beat 960, one sixteenth step 240.
 */
export const TICKS_PER_BAR = 3840;
export const TICKS_PER_BEAT = 960;
export const TICKS_PER_STEP = 240;

/** ticks → 1-based "bars.beats.sixteenths" (0 → "1.1.1", 5040 → "2.2.2"). */
export function formatPosition(ticks: number): string {
  const t = Math.max(0, Math.floor(ticks));
  const bar = Math.floor(t / TICKS_PER_BAR) + 1;
  const beat = Math.floor((t % TICKS_PER_BAR) / TICKS_PER_BEAT) + 1;
  const step = Math.floor((t % TICKS_PER_BEAT) / TICKS_PER_STEP) + 1;
  return `${bar}.${beat}.${step}`;
}

/** ticks + bpm → "m:ss.d" (0 → "0:00.0", 3840 at 120 BPM → "0:02.0"). */
export function formatTime(ticks: number, bpm: number): string {
  const safeBpm = Number.isFinite(bpm) && bpm > 0 ? bpm : 120;
  const t = Math.max(0, Number.isFinite(ticks) ? ticks : 0);
  const totalTenths = Math.floor(((t / TICKS_PER_BEAT) * (60 / safeBpm)) * 10);
  const tenths = totalTenths % 10;
  const totalSeconds = Math.floor(totalTenths / 10);
  const seconds = totalSeconds % 60;
  const minutes = Math.floor(totalSeconds / 60);
  return `${minutes}:${String(seconds).padStart(2, "0")}.${tenths}`;
}
