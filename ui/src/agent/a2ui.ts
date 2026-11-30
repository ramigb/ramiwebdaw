import { z } from "zod";

// A deliberately bounded, literal-value subset of A2UI v0.9.1's Basic
// catalog. No executable code, arbitrary URLs, model-supplied dispatches,
// data bindings, or external catalogs. Expand the supported catalog only
// when the client has a safe, tested implementation of a component.
const VERSION = "v0.9.1";
const CATALOG = "https://a2ui.org/specification/v0_9_1/catalogs/basic/catalog.json";
const id = z.string().min(1).max(64);
const text = z.string().min(1).max(400);
const children = z.array(id).min(1).max(8);
const component = z.discriminatedUnion("component", [
  z.strictObject({ id, component: z.literal("Text"), text, variant: z.enum(["h2", "h3", "body", "caption"]).optional() }),
  z.strictObject({ id, component: z.literal("Card"), child: id }),
  z.strictObject({ id, component: z.literal("Column"), children }),
  z.strictObject({ id, component: z.literal("Row"), children }),
  z.strictObject({
    id, component: z.literal("Button"), child: id,
    variant: z.enum(["primary", "borderless"]).optional(),
    action: z.strictObject({
      event: z.strictObject({
        name: z.literal("suggestPrompt"),
        context: z.strictObject({ prompt: text }),
      }),
    }),
  }),
]);
const create = z.strictObject({
  version: z.literal(VERSION),
  createSurface: z.strictObject({ surfaceId: id, catalogId: z.literal(CATALOG) }),
});
const update = z.strictObject({
  version: z.literal(VERSION),
  updateComponents: z.strictObject({ surfaceId: id, components: z.array(component).min(1).max(32) }),
});

export type StudioComponent = z.infer<typeof component>;
export interface StudioSurface {
  components: ReadonlyMap<string, StudioComponent>;
}

/** One complete surface per block. Reject incomplete or recursive graphs
 * before touching the DOM. The only event fills the user-controlled composer. */
export function parseSurface(jsonl: string): StudioSurface | null {
  if (jsonl.length > 12_000) return null;
  try {
    const lines = jsonl.trim().split(/\r?\n/).filter((line) => line.trim() !== "");
    if (lines.length !== 2) return null;
    const a = create.parse(JSON.parse(lines[0]));
    const b = update.parse(JSON.parse(lines[1]));
    if (a.createSurface.surfaceId !== b.updateComponents.surfaceId) return null;
    const components = new Map(b.updateComponents.components.map((c) => [c.id, c]));
    if (components.size !== b.updateComponents.components.length) return null;
    const seen = new Set<string>();
    const walk = (key: string, depth: number): boolean => {
      const c = components.get(key);
      if (!c || depth > 8 || seen.has(key)) return false;
      seen.add(key);
      if (c.component === "Text") return true;
      if (c.component === "Button")
        return components.get(c.child)?.component === "Text" && walk(c.child, depth + 1);
      return c.component === "Card"
        ? walk(c.child, depth + 1)
        : c.children.every((child) => walk(child, depth + 1));
    };
    return walk("root", 0) && seen.size === components.size ? { components } : null;
  } catch {
    return null;
  }
}

export interface StudioReply {
  text: string;
  surfaces: StudioSurface[];
  unavailable: boolean;
  pending: boolean;
}

/** Assistant messages retain the wire text in project chat. Display
 * complete validated blocks as UI, keeping prose (and invalid-block
 * fallback) readable. Never interpret user messages. */
export function splitStudioReply(reply: string, streaming = false): StudioReply {
  const surfaces: StudioSurface[] = [];
  let unavailable = false;
  let pending = false;
  const marker = /^\s*```a2ui[ \t]*\r?\n/gm;
  let cursor = 0;
  let visible = "";
  for (;;) {
    const start = marker.exec(reply);
    if (!start) break;
    visible += reply.slice(cursor, start.index);
    const end = /^\s*```[ \t]*(?:\r?\n|$)/gm;
    end.lastIndex = marker.lastIndex;
    const close = end.exec(reply);
    if (!close) {
      pending = streaming;
      unavailable ||= !streaming;
      cursor = reply.length;
      break;
    }
    const surface = parseSurface(reply.slice(marker.lastIndex, close.index));
    if (surface && surfaces.length < 3) surfaces.push(surface);
    else unavailable = true;
    visible += "\n";
    cursor = end.lastIndex;
    marker.lastIndex = cursor;
  }
  visible += reply.slice(cursor);
  return { text: visible.trim(), surfaces, unavailable, pending };
}

/** Advertise exactly what our Solid renderer supports. Kept out of the
 * base system prompt so the dock and headless agents remain unchanged. */
export const STUDIO_UI_PROMPT = `
When useful, Agent Studio supports optional interactive choices using a bounded
A2UI v0.9.1 Basic catalog. Music changes still use the normal DAW tools.
After a short human-readable reply, you may append a fenced a2ui block with
exactly two JSONL messages: createSurface then updateComponents (root id "root").
Use literal Text (optional variant h2, h3, body, caption), Card (child),
Column or Row (children: array of ids), and Button (child: Text id,
action.event.name: "suggestPrompt", action.event.context.prompt: plain text).
Every component id must be unique and reachable from root; no data binding,
external URLs, other events, or extra component properties. Clicking a button
only fills the composer; the musician decides whether to send it.
Example:
\`\`\`a2ui
{"version":"v0.9.1","createSurface":{"surfaceId":"ideas","catalogId":"https://a2ui.org/specification/v0_9_1/catalogs/basic/catalog.json"}}
{"version":"v0.9.1","updateComponents":{"surfaceId":"ideas","components":[{"id":"root","component":"Row","children":["a","b"]},{"id":"a","component":"Button","child":"al","action":{"event":{"name":"suggestPrompt","context":{"prompt":"Make the drums more laid-back, keeping the melody."}}}},{"id":"al","component":"Text","text":"Laid back"},{"id":"b","component":"Button","child":"bl","action":{"event":{"name":"suggestPrompt","context":{"prompt":"Try a more energetic drum groove, keeping the melody."}}}},{"id":"bl","component":"Text","text":"More energy"}]}}
\`\`\`
Only use these choices when they genuinely help the musician, not every turn.
Do not pretend to have generated or played music if you have not used the tools.
`;
