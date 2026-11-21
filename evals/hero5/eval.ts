/**
 * Hero prompt 5: "Arrange my loops into a full song following this
 * energy curve."
 *
 * Every trial seeds the fixture (5 role tracks with a 1-bar loop clip
 * each, 4 contiguous 4-bar sections, a drawn low→mid→high→low energy
 * curve — fixture.ts), records the live `get_context` snapshot and the
 * branch list, runs one agent turn, then checks the result. `check`
 * sees the post-turn live context and proves it is unchanged —
 * `fill_from_curve` writes into a NEW branch's fork only. `afterTurn`
 * (the turn's transaction is closed by then, so `switch_branch` is
 * allowed again) diffs `list_branches` (+exactly 1), switches to the
 * new branch and runs `checkHero5` there: every section exists and
 * the sounding counts follow the curve.
 */
import { checkHero5, checkLiveUnchanged } from "./check";
import { BAR, ENERGY_POINTS, LOOP_NOTES, ROLES, SECTIONS } from "./fixture";
import type { EvalDefinition, EvalTransport } from "../types";

type Obj = Record<string, unknown>;

const obj = (v: unknown): Obj | null =>
  typeof v === "object" && v !== null ? (v as Obj) : null;

const str = (v: unknown): string | null =>
  typeof v === "string" && v.length > 0 ? v : null;

/** The live context snapshot this trial's turn must leave untouched —
 *  the CAPPED shape (`args:{}`), same as the harness hands `check`. */
let liveBefore: unknown = null;

/** Same snapshot at full fidelity — `afterTurn` re-verifies tracks,
 *  clips and mutes, which the capped context collapses away. */
let liveBeforeFull: unknown = null;

/** Branch ids that existed before the turn — the new one is the fill's. */
let branchesBefore = new Set<string>();

/** A setup dispatch that must succeed — failure aborts the trial. */
async function must(
  transport: EvalTransport,
  cmd: string,
  args: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  const r = await transport.dispatch({ cmd, args });
  if (!r.ok) throw new Error(`setup failed: ${cmd}: ${r.error.message}`);
  return typeof r.value === "object" && r.value !== null
    ? (r.value as Record<string, unknown>)
    : {};
}

/** The ids in a `list_branches` reply. */
const branchIds = (value: unknown): string[] => {
  const list = obj(value)?.branches;
  if (!Array.isArray(list)) return [];
  const ids: string[] = [];
  for (const b of list) {
    const id = str(obj(b)?.id);
    if (id !== null) ids.push(id);
  }
  return ids;
};

const hero5: EvalDefinition = {
  id: "hero5",
  prompt: "Arrange my loops into a full song following this energy curve.",
  plan: "hero5",

  async setup(transport) {
    // A stale open transaction would make new_project fail; close it.
    await transport
      .dispatch({ cmd: "end_tx", args: {} })
      .catch(() => undefined);
    liveBefore = null;
    liveBeforeFull = null;
    branchesBefore = new Set();

    await must(transport, "new_project", {});
    // The loops: one track per ladder rung, each with a noted 1-bar
    // pattern clip at tick 0 — what "my loops" means in this prompt.
    for (const role of ROLES) {
      const added = await must(transport, "add_track", {
        kind: "instrument",
        name: role,
      });
      const track = added.track_id;
      await must(transport, "set_track_role", { track, role });
      const created = await must(transport, "create_pattern", { track });
      await must(transport, "add_notes", {
        pattern: created.pattern_id,
        notes: LOOP_NOTES,
      });
      await must(transport, "add_pattern_clip", {
        track,
        slot: created.slot_id,
        start: 0,
        len: BAR,
      });
    }
    // The sections the arrangement shapes around…
    for (const s of SECTIONS) {
      await must(transport, "add_section", {
        name: s.name,
        start: s.start,
        end: s.end,
      });
    }
    // …and the curve the user drew ("this energy curve").
    await must(transport, "set_energy_points", { points: ENERGY_POINTS });

    liveBefore = await transport.query({
      query: "get_context",
      args: {},
    });
    liveBeforeFull = await transport.query({
      query: "get_context",
      args: { full: true },
    });
    const lb = await must(transport, "list_branches", {});
    branchesBefore = new Set(branchIds(lb));
  },

  // The live branch must be byte-identical: the fill writes into the
  // new branch's fork, never the live doc.
  check: (context) => checkLiveUnchanged(liveBefore, context),

  async afterTurn(transport) {
    const failures: string[] = [];
    // The live branch must still be untouched — at full fidelity this
    // time, where clips and their mute flags are visible (the capped
    // context `check` compared collapses tracks to {id,name}).
    const liveAfterFull = await transport.query({
      query: "get_context",
      args: { full: true },
    });
    failures.push(
      ...checkLiveUnchanged(liveBeforeFull, liveAfterFull).failures,
    );

    const lb = await transport.dispatch({ cmd: "list_branches", args: {} });
    if (!lb.ok) {
      failures.push(`list_branches after the turn failed: ${lb.error.message}`);
      return failures;
    }
    const ids = branchIds(lb.value);
    const grew = ids.length - branchesBefore.size;
    if (grew !== 1) {
      failures.push(
        `the branch list grew by ${grew}, expected exactly 1 — ` +
          "the arrangement must land in exactly one new branch",
      );
    }
    const newIds = ids.filter((id) => !branchesBefore.has(id));
    if (newIds.length === 0) {
      failures.push(
        "no new branch appeared during the turn — nothing was arranged",
      );
    } else {
      const branch = newIds[0];
      const sw = await transport.dispatch({
        cmd: "switch_branch",
        args: { branch },
      });
      if (!sw.ok) {
        failures.push(
          `switch_branch to the new branch "${branch}" failed: ${sw.error.message}`,
        );
      } else {
        const context = await transport.query({
          query: "get_context",
          args: { full: true },
        });
        failures.push(...checkHero5({ context }).failures);
      }
    }
    // Leave the headless as found: every eval's setup starts with
    // new_project anyway, so no switch-back — just be sure no
    // transaction is dangling.
    await transport
      .dispatch({ cmd: "end_tx", args: {} })
      .catch(() => undefined);
    return failures;
  },
};

export default hero5;
