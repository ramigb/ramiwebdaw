/**
 * The docked view switcher at the top of the main area — the visible
 * counterpart of the F5/F6/F7/F9 keys, so no view switch is
 * keyboard-only. Each tab activates through the same `show` path the
 * keys use; the pressed tab is the get_context mirror's `view.view`,
 * never a local signal. When no view is reported yet the mirror's
 * fallback matches the main view's own default (Steps).
 */
import { For, type JSX } from "solid-js";
import { Grid3x3, Piano, Rows3, SlidersVertical } from "lucide-solid";
import { viewState } from "./openPattern";
import type { ContextMirror } from "./store";

type MainView = "playlist" | "steps" | "piano" | "mixer";

const TABS: ReadonlyArray<{
  view: MainView;
  label: string;
  keyHint: string;
  /** data-testid of the view root that grabs focus on activation. */
  focus: string;
  icon: () => JSX.Element;
}> = [
  { view: "playlist", label: "Playlist", keyHint: "F5", focus: "playlist", icon: () => <Rows3 /> },
  { view: "steps", label: "Steps", keyHint: "F6", focus: "step-sequencer", icon: () => <Grid3x3 /> },
  { view: "piano", label: "Piano", keyHint: "F7", focus: "piano-roll", icon: () => <Piano /> },
  { view: "mixer", label: "Mixer", keyHint: "F9", focus: "mixer", icon: () => <SlidersVertical /> },
];

export default function ViewTabs(props: {
  context: ContextMirror;
  onActivate: (view: MainView, focusTestId: string) => void;
}) {
  const active = () => {
    const view = viewState(props.context())?.view;
    return TABS.some((tab) => tab.view === view) ? view : "steps";
  };
  return (
    <div class="view-tabs" data-testid="view-tabs" aria-label="Views">
      <For each={TABS}>
        {(tab) => (
          <button
            type="button"
            class="view-tab"
            data-testid={`view-tab-${tab.view}`}
            aria-pressed={active() === tab.view}
            title={`${tab.label} (${tab.keyHint})`}
            onClick={() => props.onActivate(tab.view, tab.focus)}
          >
            {tab.icon()}
            <span class="view-tab-key" aria-hidden="true">{tab.keyHint}</span>
            <span>{tab.label}</span>
          </button>
        )}
      </For>
    </div>
  );
}
