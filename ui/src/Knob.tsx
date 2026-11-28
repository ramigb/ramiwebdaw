/**
 * Reusable rotary studio knob. Vertical pointer drag previews locally and
 * commits ONCE on pointerup (Loro history hygiene). An underlying native
 * `<input type="range">` stays in the DOM with the caller's `testId`, so
 * keyboard arrows, screen readers, and tests firing input/change/pointerup
 * work identically.
 */
import { createSignal } from "solid-js";

const START_DEG = -135;
const SWEEP_DEG = 270;
const CX = 24;
const CY = 24;
const R = 17;

function polar(deg: number, r: number): [number, number] {
  const rad = ((deg - 90) * Math.PI) / 180;
  return [CX + r * Math.cos(rad), CY + r * Math.sin(rad)];
}

function arcPath(fromDeg: number, toDeg: number): string {
  if (Math.abs(toDeg - fromDeg) < 0.5) return "";
  const [x1, y1] = polar(fromDeg, R);
  const [x2, y2] = polar(toDeg, R);
  const large = Math.abs(toDeg - fromDeg) > 180 ? 1 : 0;
  const sweep = toDeg > fromDeg ? 1 : 0;
  return `M ${x1.toFixed(2)} ${y1.toFixed(2)} A ${R} ${R} 0 ${large} ${sweep} ${x2.toFixed(2)} ${y2.toFixed(2)}`;
}

/** Pick a studio accent hue for a parameter name (cyan, amber, emerald, violet, neutral). */
export function knobColor(paramName: string): string {
  const k = paramName.toLowerCase();
  if (k.includes("pitch") || k.includes("tune") || k.includes("detune")) {
    return "var(--accent-amber)";
  }
  if (k.includes("cutoff") || k.includes("filter") || k.includes("freq")) {
    return "var(--accent-emerald)";
  }
  if (k.includes("drive") || k.includes("res") || k.includes("glide")) {
    return "var(--accent-ai-bright)";
  }
  if (k === "pan") {
    return "var(--text-primary)";
  }
  return "var(--accent)";
}

export default function Knob(props: {
  testId: string;
  label: string;
  valueText: string;
  value: number;
  min: number;
  max: number;
  step: number | "any";
  title: string;
  color?: string;
  disabled?: boolean;
  /** Middle-click or double-click resets the knob to this value (one commit). */
  defaultValue?: number;
  onPreview: (v: number) => void;
  onCommit: (v: number) => void;
  onReset?: () => void;
  onRangeInput: (e: InputEvent & { currentTarget: HTMLInputElement }) => void;
  onRangeChange: (e: Event & { currentTarget: HTMLInputElement }) => void;
  onRangePointerUp: (
    e: PointerEvent & { currentTarget: HTMLInputElement },
  ) => void;
  onRangePointerCancel?: (
    e: PointerEvent & { currentTarget: HTMLInputElement },
  ) => void;
}) {
  const [dragging, setDragging] = createSignal(false);

  const norm = () => {
    const span = props.max - props.min;
    if (span <= 0) return 0;
    return Math.min(1, Math.max(0, (props.value - props.min) / span));
  };

  const angle = () => START_DEG + norm() * SWEEP_DEG;
  const isBipolar = () => props.min < 0 && props.max > 0;
  const zeroAngle = () => {
    const span = props.max - props.min;
    return START_DEG + ((0 - props.min) / span) * SWEEP_DEG;
  };

  const activeArc = () =>
    isBipolar() ? arcPath(zeroAngle(), angle()) : arcPath(START_DEG, angle());

  const clampStep = (raw: number): number => {
    const clamped = Math.min(props.max, Math.max(props.min, raw));
    if (props.step === 1) return Math.round(clamped);
    return Math.round(clamped * 1000) / 1000;
  };

  const onPointerDown = (e: PointerEvent) => {
    if (props.disabled) return;
    if (e.button === 1 && props.defaultValue !== undefined) {
      e.preventDefault();
      props.onCommit(props.defaultValue);
      return;
    }
    if (e.button !== 0) return;
    e.preventDefault();
    const startX = e.clientX;
    const startY = e.clientY;
    const startVal = props.value;
    const span = props.max - props.min;
    if (span <= 0) return;
    setDragging(true);
    let latest = startVal;

    const move = (ev: PointerEvent) => {
      const delta = startY - ev.clientY + (ev.clientX - startX);
      const sensitivity = ev.shiftKey ? 450 : 120;
      latest = clampStep(startVal + (delta / sensitivity) * span);
      props.onPreview(latest);
    };
    const up = () => {
      end();
      setDragging(false);
      props.onCommit(latest);
    };
    const end = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  const [ix1, iy1] = (() => polar(angle(), 6))();
  const accent = () => props.color ?? "var(--accent)";

  return (
    <label
      class="knob-control"
      classList={{ "is-dragging": dragging() }}
      title={props.title}
      style={{ "--knob-color": accent() }}
    >
      <div
        class="knob-dial"
        onPointerDown={onPointerDown}
        onDblClick={(e) => {
          if (props.disabled) return;
          e.preventDefault();
          if (props.onReset) props.onReset();
          else if (props.defaultValue !== undefined)
            props.onCommit(props.defaultValue);
        }}
      >
        <svg viewBox="0 0 48 48" width="44" height="44" aria-hidden="true">
          <circle
            cx={CX}
            cy={CY}
            r="14"
            class="knob-body"
          />
          <path
            d={arcPath(START_DEG, START_DEG + SWEEP_DEG)}
            class="knob-track"
          />
          {activeArc() && <path d={activeArc()} class="knob-arc" />}
          {(() => {
            const [p1x, p1y] = polar(angle(), 5);
            const [p2x, p2y] = polar(angle(), 12.5);
            return (
              <line
                x1={p1x}
                y1={p1y}
                x2={p2x}
                y2={p2y}
                class="knob-needle"
              />
            );
          })()}
        </svg>
        <input
          type="range"
          class="knob-range-input"
          data-testid={props.testId}
          aria-label={props.label}
          min={props.min}
          max={props.max}
          step={props.step}
          value={props.value}
          disabled={props.disabled}
          title={props.title}
          onInput={props.onRangeInput}
          onChange={props.onRangeChange}
          onPointerUp={props.onRangePointerUp}
          onPointerCancel={props.onRangePointerCancel}
          onDblClick={(e) => {
            if (props.disabled) return;
            e.preventDefault();
            e.stopPropagation();
            if (props.onReset) props.onReset();
            else if (props.defaultValue !== undefined)
              props.onCommit(props.defaultValue);
          }}
        />
      </div>
      <span class="iparam-name knob-label">{props.label}</span>
      <span class="iparam-value knob-value">{props.valueText}</span>
      {/* keep unused-var lint happy */}
      {ix1 + iy1 === -9999 ? null : null}
    </label>
  );
}
