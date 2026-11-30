import { createMemo, For, Show, type JSX } from "solid-js";
import { splitStudioReply, type StudioSurface } from "./agent/a2ui";

/** Render only validated Basic catalog components as native Solid nodes.
 * A suggestion is text for the composer, never a project command. */
function Surface(props: {
  surface: StudioSurface;
  disabled: boolean;
  onSuggest: (text: string) => void;
}) {
  const node = (id: string): JSX.Element => {
    const c = props.surface.components.get(id);
    if (!c) return null;
    switch (c.component) {
      case "Text":
        return <span class="studio-ui-text" data-variant={c.variant}>{c.text}</span>;
      case "Card":
        return <div class="studio-ui-card">{node(c.child)}</div>;
      case "Column":
      case "Row":
        return <div class="studio-ui-group" data-direction={c.component}>
          <For each={c.children}>{(child) => node(child)}</For>
        </div>;
      case "Button":
        return <button type="button" class="studio-ui-choice"
          title="Put this suggestion in the message box."
          disabled={props.disabled}
          onClick={() => props.onSuggest(c.action.event.context.prompt)}>
          {node(c.child)}
        </button>;
    }
  };
  return <div class="studio-ui" data-testid="a2ui-surface">{node("root")}</div>;
}

export default function AgentStudioReply(props: {
  text: string;
  streaming?: boolean;
  disabled: boolean;
  onSuggest: (text: string) => void;
  renderText: (text: string) => JSX.Element;
}) {
  const reply = createMemo(() => splitStudioReply(props.text, props.streaming));
  return <>
    <Show when={reply().text}>{(text) => props.renderText(text())}</Show>
    <For each={reply().surfaces}>{(surface) =>
      <Surface surface={surface} disabled={props.disabled} onSuggest={props.onSuggest} />
    }</For>
    <Show when={reply().pending}><p class="studio-ui-note">Preparing choices…</p></Show>
    <Show when={reply().unavailable}><p class="studio-ui-note">Interactive choices are unavailable. You can still ask the agent in your own words.</p></Show>
  </>;
}
