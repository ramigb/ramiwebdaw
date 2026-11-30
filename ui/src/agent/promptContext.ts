import type { Transport } from "../transport/transport";

/** Current project and active taste notes for the next user message.
 * Shared by API and CLI agents; either query may fail independently.
 */
export async function withPromptContext(
  transport: Transport,
  prompt: string,
): Promise<string> {
  // Context injection: the project snapshot rides at the top of the
  // user message so "make THIS louder" can resolve the selection.
  let context: unknown = null;
  try {
    context = await transport.query({
      query: "get_context",
      args: {},
    } as Parameters<Transport["query"]>[0]);
  } catch {
    // No context available yet (e.g. no project): the turn still runs.
  }
  // The active taste profile rides along too — name + notes only (the
  // stats stay reachable through the get_taste tool, so the block stays
  // small). Best effort: a failed get_taste or a note-less profile
  // adds nothing and the turn still runs.
  let tasteBlock = "";
  try {
    const reply = (await transport.query({
      query: "get_taste",
      args: {},
    } as Parameters<Transport["query"]>[0])) as {
      active?: { name?: unknown; notes?: unknown };
    };
    const active = reply?.active;
    const notes = Array.isArray(active?.notes)
      ? active.notes.filter((n): n is string => typeof n === "string")
      : [];
    if (notes.length > 0) {
      const name = typeof active?.name === "string" ? active.name : "";
      tasteBlock = `<taste>\n${JSON.stringify({ name, notes })}\n</taste>\n\n`;
    }
  } catch {
    // No taste store reachable: the turn still runs without <taste>.
  }
  return (
    (context == null
      ? ""
      : `<context>\n${JSON.stringify(context)}\n</context>\n\n`) +
    tasteBlock +
    prompt
  );
}
