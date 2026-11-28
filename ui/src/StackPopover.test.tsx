import { cleanup, fireEvent, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const dispatch = async (
  transport: FakeTransport,
  cmd: { cmd: string; args: Record<string, unknown> },
) => {
  const r = await transport.dispatch(
    cmd as Parameters<FakeTransport["dispatch"]>[0],
  );
  if (!r.ok) throw new Error(`seed dispatch failed: ${r.error.message}`);
  return r.value as Record<string, unknown>;
};

/** A track with one clip whose slot holds `variants` alternatives;
 * `notes` notes are seeded on variant 0 (the active one). */
const seedStack = async (
  transport: FakeTransport,
  variants: number,
  notes = true,
) => {
  const { track_id } = await dispatch(transport, {
    cmd: "add_track",
    args: { kind: "instrument" },
  });
  const { pattern_id, slot_id } = await dispatch(transport, {
    cmd: "create_pattern",
    args: { track: track_id },
  });
  if (notes) {
    await dispatch(transport, {
      cmd: "add_notes",
      args: {
        pattern: pattern_id,
        notes: [
          { key: 36, start: 0, len: 240 },
          { key: 38, start: 960, len: 240 },
          { key: 42, start: 1920, len: 240 },
          { key: 36, start: 2880, len: 240 },
        ],
      },
    });
  }
  for (let i = 0; i < variants - 1; i++) {
    await dispatch(transport, {
      cmd: "add_alternative",
      args: { slot: slot_id, from: "empty" },
    });
    await dispatch(transport, {
      cmd: "set_active_alternative",
      args: { slot: slot_id, index: 0 },
    });
  }
  const { clip_id } = await dispatch(transport, {
    cmd: "add_pattern_clip",
    args: { track: track_id, slot: slot_id, start: 0 },
  });
  return {
    track: track_id as string,
    pattern: pattern_id as string,
    slot: slot_id as string,
    clip: clip_id as string,
  };
};

/** Render the app and focus the playlist through the `show` command —
 * the same path F5 takes. */
const renderPlaylist = async (transport: FakeTransport) => {
  const utils = render(() => <App transport={transport} />);
  await dispatch(transport, { cmd: "show", args: { view: "playlist" } });
  await waitFor(() => utils.getByTestId("playlist"));
  return utils;
};

const callsOf = (spy: { mock: { calls: unknown[][] } }, name: string) =>
  spy.mock.calls.filter(([c]) => (c as { cmd?: string }).cmd === name);

const slotVariants = async (transport: FakeTransport, slot: string) =>
  (await transport.query({ query: "get_slot", args: { slot } })) as {
    active: number;
    variants: unknown[];
  };

/** `get_pattern` → `{ origin, notes }` with note ids stripped — dice
 * rewrites ids, so equality is about the musical fields. */
const patternNotes = async (transport: FakeTransport, pattern: string) => {
  const { pattern: p } = (await transport.query({
    query: "get_pattern",
    args: { pattern },
  })) as {
    pattern: {
      origin: unknown;
      notes: {
        id: string;
        key: number;
        start: number;
        len: number;
        vel: number;
        detune: number;
      }[];
    };
  };
  return {
    origin: p.origin,
    notes: p.notes.map(({ id: _id, ...rest }) => rest),
  };
};

describe("stack popover dice", () => {
  it("popover Dice button uses the strength slider value", async () => {
    const transport = new FakeTransport();
    const { clip, slot } = await seedStack(transport, 2);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId(`playlist-clip-${clip}-stack`));
    await waitFor(() => getByTestId("stack-popover"));

    const slider = getByTestId("stack-dice-strength") as HTMLInputElement;
    expect(slider.value).toBe("0.5");
    fireEvent.input(slider, { target: { value: "0.8" } });
    fireEvent.click(getByTestId("stack-dice"));

    // One dispatch per click, carrying the slider's strength.
    const dice = callsOf(spy, "dice");
    expect(dice).toHaveLength(1);
    expect(dice[0][0]).toEqual({
      cmd: "dice",
      args: { slot, clip, strength: 0.8, move: "surprise" },
    });
    await waitFor(async () =>
      expect((await slotVariants(transport, slot)).variants).toHaveLength(3),
    );
  });

  it("a named move chip rolls that move and names the alternative", async () => {
    const transport = new FakeTransport();
    const { clip, slot } = await seedStack(transport, 1);
    const { getByTestId } = await renderPlaylist(transport);
    const spy = vi.spyOn(transport, "dispatch");

    fireEvent.click(getByTestId(`playlist-clip-${clip}-stack`));
    await waitFor(() => getByTestId("stack-popover"));
    // The seeded slot is on a kit track: the drum moves are offered.
    fireEvent.click(getByTestId("stack-dice-fill"));
    const dice = callsOf(spy, "dice");
    expect(dice).toHaveLength(1);
    expect((dice[0][0] as { args: { move: string } }).args.move).toBe("fill");
    await waitFor(() =>
      expect(getByTestId("stack-variant-1").textContent).toContain("· Fill"),
    );
  });

  it("fake dice is deterministic for a seed", async () => {
    const transport = new FakeTransport();
    const { slot, pattern } = await seedStack(transport, 1);

    const r1 = await dispatch(transport, {
      cmd: "dice",
      args: { slot, strength: 0.5, seed: 42 },
    });
    expect(r1.seed).toBe(42);
    expect(r1.index).toBe(1);
    // Flip back so the second roll starts from the same source.
    await dispatch(transport, {
      cmd: "set_active_alternative",
      args: { slot, index: 0 },
    });
    const r2 = await dispatch(transport, {
      cmd: "dice",
      args: { slot, strength: 0.5, seed: 42 },
    });
    expect(r2.seed).toBe(42);
    expect(r2.index).toBe(2);
    expect(r2.changed_notes).toBe(r1.changed_notes);

    // Same seed + same source → identical notes (ids aside); the new
    // pattern carries the dice origin like the core's.
    const p1 = await patternNotes(transport, r1.pattern_id as string);
    const p2 = await patternNotes(transport, r2.pattern_id as string);
    expect(p2.notes).toEqual(p1.notes);
    expect(p2.origin).toEqual({
      type: "dice",
      parent: pattern,
      seed: 42,
      strength: 0.5,
      focus: "all",
    });
    // And the stack grew + activated each roll.
    const s = await slotVariants(transport, slot);
    expect(s.variants).toHaveLength(3);
    expect(s.active).toBe(2);
  });

  it("fake dice rejects a bad slot, strength and empty pattern", async () => {
    const transport = new FakeTransport();
    const { slot } = await seedStack(transport, 1, false);

    const badSlot = await transport.dispatch({
      cmd: "dice",
      args: { slot: "nope", strength: 0.5 },
    });
    expect(badSlot.ok).toBe(false);
    if (!badSlot.ok) expect(badSlot.error.message).toContain("Existing slots");

    const badStrength = await transport.dispatch({
      cmd: "dice",
      args: { slot, strength: 2 },
    });
    expect(badStrength.ok).toBe(false);
    if (!badStrength.ok) {
      expect(badStrength.error.message).toContain("between 0 and 1");
    }

    // The seeded pattern has no notes — dice needs notes to vary.
    const empty = await transport.dispatch({
      cmd: "dice",
      args: { slot, strength: 0.5 },
    });
    expect(empty.ok).toBe(false);
    if (!empty.ok) expect(empty.error.message).toContain("no notes");
  });
});
