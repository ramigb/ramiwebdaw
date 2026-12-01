/**
 * Docked Resynth sculpting panel (lives inside InstrumentPanel's Instrument tab).
 *
 * Draws an interactive partial-amplitude bar picture (canvas 2D) the user can
 * paint across to edit per-partial gains, plus brightness tilt, decay stretch,
 * envelope freeze, and morph controls. Every continuous gesture previews
 * locally and commits ONCE on pointer/slider release via `sculpt_resynth`.
 * Uses `theme.css` tokens (cyan `--accent`, never violet).
 */
import { createEffect, createSignal, For, Show } from "solid-js";
import type { Transport } from "./transport";
import { uiError, type UiError } from "./uiError";
import { createCommitHold } from "./commitHold";

export interface ResynthPartialView {
  freq_ratio: number;
  gain: number;
  env: number[];
}

export interface ResynthModelView {
  source_name: string;
  f0_hz: number;
  root_key: number;
  duration_sec: number;
  partials: ResynthPartialView[];
  attack_audio: string | null;
  attack_ms: number;
  brightness: number;
  decay_stretch: number;
  freeze_sec: number | null;
  morph_amount: number;
  morph_target: { source_name: string } | null;
}

export interface AudioEntry {
  id: string;
  name: string;
}

export function ResynthView(props: {
  trackId: string;
  model: ResynthModelView;
  audioList: AudioEntry[];
  transport: Transport;
  readOnly: boolean;
  onError(err: UiError | null): void;
}) {
  let canvasRef: HTMLCanvasElement | undefined;

  // Local gesture previews (committed once on release).
  const [draftGains, setDraftGains] = createSignal<Record<number, number> | null>(null);
  const brightnessHold = createCommitHold(() => props.model.brightness);
  const decayHold = createCommitHold(() => props.model.decay_stretch);
  const freezeHold = createCommitHold(
    () => props.model.freeze_sec ?? props.model.duration_sec * 0.25,
  );
  const morphHold = createCommitHold(() => props.model.morph_amount);
  const [morphing, setMorphing] = createSignal(false);

  let painting = false;

  const currentBrightness = () => brightnessHold.draft() ?? props.model.brightness;
  const currentDecay = () => decayHold.draft() ?? props.model.decay_stretch;
  const currentFreeze = () =>
    freezeHold.draft() ?? props.model.freeze_sec ?? props.model.duration_sec * 0.25;
  const currentMorph = () => morphHold.draft() ?? props.model.morph_amount;

  const partialGain = (i: number): number => {
    const dg = draftGains();
    if (dg !== null && i in dg) return dg[i];
    return props.model.partials[i]?.gain ?? 1;
  };

  // Redraw partial spectrum bars whenever model or local draft changes.
  createEffect(() => {
    const canvas = canvasRef;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const partials = props.model.partials;
    const dg = draftGains();
    const bright = currentBrightness();
    const w = canvas.width;
    const h = canvas.height;

    const style = getComputedStyle(canvas);
    const bg = style.getPropertyValue("--bg-0").trim() || "#0b0e14";
    const border = style.getPropertyValue("--border").trim() || "#232a36";
    const accent = style.getPropertyValue("--accent").trim() || "#22d3ee";
    const textMuted = style.getPropertyValue("--text-2").trim() || "#94a3b8";

    ctx.fillStyle = bg;
    ctx.fillRect(0, 0, w, h);

    // Subtle horizontal guide at 1.0x gain.
    ctx.strokeStyle = border;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(0, h * 0.5);
    ctx.lineTo(w, h * 0.5);
    ctx.stroke();

    const n = Math.max(1, partials.length);
    const barW = Math.max(3, (w - 8) / n);
    let maxPeak = 1e-4;
    for (const p of partials) {
      for (const v of p.env) if (v > maxPeak) maxPeak = v;
    }

    for (let i = 0; i < partials.length; i++) {
      const p = partials[i];
      const g = dg !== null && i in dg ? dg[i] : p.gain;
      let pk = 0;
      for (const v of p.env) if (v > pk) pk = v;
      const oct = Math.log2(Math.max(1, p.freq_ratio));
      const tilt = 10 ** ((bright * oct) / 20);
      const norm = Math.min(1, ((pk / maxPeak) * g * tilt) / 1.5);
      const barH = Math.max(2, norm * (h - 14));
      const x = 4 + i * barW;
      const y = h - 4 - barH;
      ctx.fillStyle = accent;
      ctx.globalAlpha = g <= 0.01 ? 0.18 : 0.85;
      ctx.fillRect(x + 1, y, Math.max(2, barW - 2), barH);
    }
    ctx.globalAlpha = 1;
    ctx.fillStyle = textMuted;
    ctx.font = "11px Inter, sans-serif";
    ctx.fillText(
      `${partials.length} partials · drag to sculpt`,
      6,
      12,
    );
  });

  const paintAt = (e: PointerEvent) => {
    const canvas = canvasRef;
    if (!canvas || props.readOnly || props.model.partials.length === 0) return;
    const rect = canvas.getBoundingClientRect();
    const x = Math.max(0, Math.min(rect.width - 1, e.clientX - rect.left));
    const y = Math.max(0, Math.min(rect.height, e.clientY - rect.top));
    const idx = Math.min(
      props.model.partials.length - 1,
      Math.floor((x / rect.width) * props.model.partials.length),
    );
    // Top of canvas = 2.0x gain, bottom = 0.0x gain.
    const gain = Math.round(((1 - y / rect.height) * 2.0) * 100) / 100;
    const clamped = Math.max(0, Math.min(4, gain));
    setDraftGains((prev) => ({ ...(prev ?? {}), [idx]: clamped }));
  };

  const commitSculpt = async (args: Record<string, unknown>, action: string) => {
    props.onError(null);
    const r = await props.transport.dispatch({
      cmd: "sculpt_resynth",
      args: { track: props.trackId, ...args },
    });
    if (!r.ok) props.onError(uiError(action, r.error));
  };

  const commitDraftGains = async () => {
    const dg = draftGains();
    setDraftGains(null);
    if (!dg) return;
    const edits = Object.entries(dg).map(([k, gain]) => ({
      index: Number(k),
      gain,
    }));
    if (edits.length === 0) return;
    await commitSculpt({ partial_gains: edits }, "sculpt partials");
  };

  const onMorphTargetPick = async (audioId: string) => {
    if (props.readOnly || audioId === "") return;
    setMorphing(true);
    props.onError(null);
    try {
      const r = await props.transport.dispatch({
        cmd: "set_resynth_morph_target",
        args: {
          track: props.trackId,
          audio: audioId,
          amount: props.model.morph_amount > 0 ? props.model.morph_amount : 0.5,
        },
      });
      if (!r.ok) props.onError(uiError("set morph target", r.error));
    } finally {
      setMorphing(false);
    }
  };

  return (
    <div
      data-testid="resynth-panel"
      style={{
        display: "flex",
        "flex-wrap": "wrap",
        "align-items": "center",
        gap: "12px",
        padding: "4px 0",
      }}
    >
      <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
        <canvas
          ref={canvasRef}
          width={260}
          height={64}
          data-testid="resynth-partials-canvas"
          title="Drag across the partial bars to sculpt individual partial gains (commits once on release)."
          style={{
            width: "260px",
            height: "64px",
            border: "1px solid var(--border)",
            "border-radius": "var(--radius-sm)",
            cursor: props.readOnly ? "default" : "crosshair",
            "touch-action": "none",
          }}
          onPointerDown={(e) => {
            if (props.readOnly) return;
            painting = true;
            e.currentTarget.setPointerCapture(e.pointerId);
            paintAt(e);
          }}
          onPointerMove={(e) => {
            if (!painting) return;
            paintAt(e);
          }}
          onPointerUp={(e) => {
            if (!painting) return;
            painting = false;
            if (e.currentTarget.hasPointerCapture(e.pointerId)) {
              e.currentTarget.releasePointerCapture(e.pointerId);
            }
            void commitDraftGains();
          }}
          onPointerCancel={() => {
            painting = false;
            setDraftGains(null);
          }}
        />
        <span class="iparam-hint" style={{ "font-variant-numeric": "tabular-nums" }}>
          {props.model.source_name} · {props.model.f0_hz.toFixed(1)} Hz ·{" "}
          {partialGain(0).toFixed(2)}× f0
        </span>
      </div>

      <label class="iparam" title="Tilt spectral brightness in dB per octave (-12 to +12).">
        <span>Bright</span>
        <input
          type="range"
          min={-12}
          max={12}
          step={0.5}
          data-testid="resynth-brightness"
          disabled={props.readOnly}
          value={currentBrightness()}
          onInput={(e) => brightnessHold.preview(Number(e.currentTarget.value))}
          onChange={(e) => {
            const v = Number(e.currentTarget.value);
            if (!brightnessHold.commit(v)) return;
            void commitSculpt({ brightness: v }, "set resynth brightness");
          }}
        />
        <span style={{ "font-variant-numeric": "tabular-nums", "min-width": "44px" }}>
          {currentBrightness() >= 0 ? "+" : ""}
          {currentBrightness().toFixed(1)} dB
        </span>
      </label>

      <label class="iparam" title="Stretch or tighten partial & noise decay time (0.25x to 4.0x).">
        <span>Decay</span>
        <input
          type="range"
          min={0.25}
          max={4}
          step={0.05}
          data-testid="resynth-decay"
          disabled={props.readOnly}
          value={currentDecay()}
          onInput={(e) => decayHold.preview(Number(e.currentTarget.value))}
          onChange={(e) => {
            const v = Number(e.currentTarget.value);
            if (!decayHold.commit(v)) return;
            void commitSculpt(
              { decay_stretch: v },
              "set resynth decay stretch",
            );
          }}
        />
        <span style={{ "font-variant-numeric": "tabular-nums", "min-width": "38px" }}>
          {currentDecay().toFixed(2)}×
        </span>
      </label>

      <div class="iparam" style={{ display: "flex", "align-items": "center", gap: "6px" }}>
        <button
          type="button"
          data-testid="resynth-freeze-toggle"
          aria-pressed={props.model.freeze_sec !== null}
          disabled={props.readOnly}
          title="Freeze the partial spectrum at a fixed time while notes are held."
          onClick={() => {
            if (props.model.freeze_sec !== null) {
              void commitSculpt({ unfreeze: true }, "unfreeze resynth");
            } else {
              void commitSculpt(
                { freeze_sec: Math.round(currentFreeze() * 1000) / 1000 },
                "freeze resynth",
              );
            }
          }}
        >
          {props.model.freeze_sec !== null ? "Unfreeze" : "Freeze"}
        </button>
        <Show when={props.model.freeze_sec !== null}>
          <input
            type="range"
            min={0}
            max={Math.max(0.05, props.model.duration_sec)}
            step={0.01}
            data-testid="resynth-freeze-sec"
            disabled={props.readOnly}
            title="Time position in seconds to hold frozen."
            value={currentFreeze()}
            onInput={(e) => freezeHold.preview(Number(e.currentTarget.value))}
            onChange={(e) => {
              const v = Number(e.currentTarget.value);
              if (!freezeHold.commit(v)) return;
              void commitSculpt(
                { freeze_sec: v },
                "set resynth freeze time",
              );
            }}
          />
          <span style={{ "font-variant-numeric": "tabular-nums" }}>
            {currentFreeze().toFixed(2)}s
          </span>
        </Show>
      </div>

      <div class="iparam" style={{ display: "flex", "align-items": "center", gap: "6px" }}>
        <span>Morph</span>
        <select
          data-testid="resynth-morph-audio"
          disabled={props.readOnly || morphing()}
          title="Pick a second imported note to morph this resynth instrument toward."
          value=""
          onChange={(e) => {
            const v = e.currentTarget.value;
            e.currentTarget.value = "";
            void onMorphTargetPick(v);
          }}
        >
          <option value="">
            {props.model.morph_target
              ? `Target: ${props.model.morph_target.source_name}`
              : "Pick target…"}
          </option>
          <For each={props.audioList}>
            {(a) => <option value={a.id}>{a.name}</option>}
          </For>
        </select>
        <input
          type="range"
          min={0}
          max={1}
          step={0.02}
          data-testid="resynth-morph-amount"
          disabled={props.readOnly || props.model.morph_target === null}
          title="Blend between this note model (0%) and the morph target (100%)."
          value={currentMorph()}
          onInput={(e) => morphHold.preview(Number(e.currentTarget.value))}
          onChange={(e) => {
            const v = Number(e.currentTarget.value);
            if (!morphHold.commit(v)) return;
            void commitSculpt(
              { morph_amount: v },
              "set resynth morph amount",
            );
          }}
        />
        <span style={{ "font-variant-numeric": "tabular-nums", "min-width": "36px" }}>
          {Math.round(currentMorph() * 100)}%
        </span>
      </div>
    </div>
  );
}
