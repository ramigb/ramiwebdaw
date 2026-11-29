import { expect, test, type Page } from "@playwright/test";
import { TICKS_PER_BAR } from "../src/position";

// M10 story (done-when): "Fill from curve: high-energy sections have
// more active roles than low ones, and it always goes in a new
// branch" — proven on the live headless engine, not the mirror alone.
// The project is seeded over the ws helper (5 role tracks with a
// 1-bar clip each, Intro/Hook/Outro sections — the same seed
// evals/hero5/fixture.ts describes, on top of the default project's
// own Drums track). The energy curve is NOT seeded: it is drawn with
// real pointer presses on the energy lane (data-testid="energy-lane",
// the AutomationLane instance committing ONE set_energy_points per
// gesture). Then the Fill button (data-testid="energy-fill") runs its
// fill_from_curve → switch_branch pair, and truth is re-read over a
// second ws connection: undo_history for the one-commit-per-gesture
// rule, list_branches for the new branch, get_context{full:true} for
// the sounding counts and the untouched original branch.
//
// Card C-204. The headless ws URL must match playwright.config.ts's
// VITE_RDAW_WS — the app's own transport resolves the same value.
const WS_URL = process.env.RDAW_E2E_WS_URL ?? "ws://127.0.0.1:8766";

interface EngineFrame {
  id?: number;
  ok?: boolean;
  value?: unknown;
  error?: { message?: string };
}

/** One request → one reply over a fresh WebSocket opened inside the
 * page, same frame shape WsTransport sends ({id, cmd|query, args}). */
function engine(
  page: Page,
  req: { cmd?: string; query?: string; args: Record<string, unknown> },
): Promise<unknown> {
  return page.evaluate(
    ({ url, req }) =>
      new Promise<unknown>((resolve, reject) => {
        const ws = new WebSocket(url);
        const timer = setTimeout(() => {
          ws.close();
          reject(new Error("engine reply timeout"));
        }, 10_000);
        ws.onopen = () => ws.send(JSON.stringify({ id: 1, ...req }));
        ws.onerror = () => {
          clearTimeout(timer);
          reject(new Error(`websocket to ${url} failed`));
        };
        ws.onmessage = (ev) => {
          let msg: EngineFrame;
          try {
            msg = JSON.parse(String(ev.data)) as EngineFrame;
          } catch {
            return; // untrusted frame: ignore
          }
          if (msg.id !== 1) return; // pushes and other replies: not ours
          clearTimeout(timer);
          ws.close();
          if (msg.ok === true) resolve(msg.value);
          else reject(new Error(msg.error?.message ?? "engine error"));
        };
      }),
    { url: WS_URL, req },
  );
}

/** The lane height AUTOMATION_LANE_H_PX in src/AutomationLane.tsx —
 * value v maps to y = H·(1−v) inside the 40 px lane. */
const LANE_H = 40;

/** One track per fill ladder rung, in arrange order (hero5 fixture). */
const ROLES = ["drums", "bass", "chords", "lead", "fx"] as const;

/** Quiet Intro/Outro around a loud Hook — 4 bars each. */
const SECTIONS = [
  { name: "Intro", start: 0, end: 4 * TICKS_PER_BAR },
  { name: "Hook", start: 4 * TICKS_PER_BAR, end: 8 * TICKS_PER_BAR },
  { name: "Outro", start: 8 * TICKS_PER_BAR, end: 12 * TICKS_PER_BAR },
];

/** A few notes so each seeded loop's 1-bar pattern is real material. */
const LOOP_NOTES = [
  { key: 36, start: 0, len: 240, vel: 0.9 },
  { key: 38, start: 1920, len: 240, vel: 0.8 },
  { key: 42, start: 2880, len: 240, vel: 0.6 },
];

/**
 * The drawn curve, in (bar, value) pairs — the lane snaps to bars.
 * Ramps fill the bar between two same-grid points, so the step edges
 * sit inside the neighbouring sections: Intro ramps up over bar 4
 * (mean ≈0.25), the Hook holds ≈0.95 flat end to end (mean 0.95 → the
 * full ladder), Outro ramps down over bar 9 (mean ≈0.25).
 */
const CURVE: { bar: number; value: number }[] = [
  { bar: 0, value: 0.15 },
  { bar: 3, value: 0.15 },
  { bar: 4, value: 0.95 },
  { bar: 8, value: 0.95 },
  { bar: 9, value: 0.15 },
];

// The get_context/list_branches/undo_history shapes this story asserts
// on (untrusted replies — checked field by field).
interface CtxClip {
  id: string;
  type?: string;
  start: number;
  len?: number;
  muted?: boolean;
}
interface Ctx {
  project: {
    tracks?: { id: string; clips?: CtxClip[] }[];
    sections?: { id: string; name: string; start: number; end: number }[];
    energy?: { tick: number; value: number }[];
  };
  branch?: { id: string; name?: string | null };
}
interface BranchList {
  current?: string;
  branches?: { id: string }[];
}
interface UndoHistory {
  undo?: { label?: string }[];
  redo?: { label?: string }[];
}

test("energy curve → Fill → new branch thickens the Hook (live engine)", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await page.goto("/");

  // All specs share the run's one headless server: close any tx a
  // crashed turn left open and reset to the default project.
  await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
  await engine(page, { cmd: "new_project", args: {} });

  const ctxQuery = (full?: boolean) =>
    engine(page, {
      query: "get_context",
      args: full === true ? { full: true } : {},
    }) as Promise<Ctx>;
  const listBranches = () =>
    engine(page, { cmd: "list_branches", args: {} }) as Promise<BranchList>;
  const undoCount = async () =>
    (
      (await engine(page, {
        query: "undo_history",
        args: { limit: 200 },
      })) as UndoHistory
    ).undo?.length ?? -1;

  let originalBranch: string | undefined;
  try {
    // Seed over the ws helper, on top of the default project's own
    // Drums track: one instrument track per ladder rung, a noted
    // 1-bar pattern clip at tick 0, and the three 4-bar sections.
    for (const role of ROLES) {
      const added = (await engine(page, {
        cmd: "add_track",
        args: { kind: "instrument", name: role },
      })) as { track_id: string };
      const track = added.track_id;
      await engine(page, {
        cmd: "set_track_role",
        args: { track, role },
      });
      const created = (await engine(page, {
        cmd: "create_pattern",
        args: { track },
      })) as { pattern_id: string; slot_id: string };
      await engine(page, {
        cmd: "add_notes",
        args: { pattern: created.pattern_id, notes: LOOP_NOTES },
      });
      await engine(page, {
        cmd: "add_pattern_clip",
        args: {
          track,
          slot: created.slot_id,
          start: 0,
          len: TICKS_PER_BAR,
        },
      });
    }
    for (const s of SECTIONS) {
      await engine(page, {
        cmd: "add_section",
        args: { name: s.name, start: s.start, end: s.end },
      });
    }

    // Re-read the seeded project into the mirror.
    await page.goto("/");
    const playlist = page.getByTestId("playlist");
    await expect(playlist).toBeVisible();
    const ticksPerPx = Number(await playlist.getAttribute("data-ticks-per-px"));
    expect(ticksPerPx).toBeGreaterThan(0);
    const px = (ticks: number) => ticks / ticksPerPx;

    // Six lanes: the default Drums track plus the 5 role tracks.
    await expect(page.locator("[data-testid^='playlist-lane-']")).toHaveCount(
      6,
    );
    await expect(
      page.locator("[data-testid^='playlist-section-'][data-start]"),
    ).toHaveCount(3);

    // IN THE UI: draw the curve — one press+release per breakpoint on
    // the energy lane's svg (x = ticks, y = 0–1 over the lane height).
    // The lane is hidden by default: the toolbar Energy button shows it.
    await page.getByTestId("playlist-energy-toggle").click();
    const energySvg = page.getByTestId("auto-lane-energy");
    // The lane is already in view at the top; scrollIntoView would scroll
    // the timeline sideways and park bar 1 under the sticky track heads.
    // Hide the browser so bars 1–10 fit on screen next to the heads.
    await page.getByTestId("browser-toggle").click();
    await page.locator(".pl-scroll").evaluate((el) => {
      el.scrollLeft = 0;
      el.scrollTop = 0;
    });
    const laneBox = (await energySvg.boundingBox())!;
    const energyPoints = energySvg.locator("[data-testid^='auto-point-']");

    let committed = await undoCount();
    for (const [i, p] of CURVE.entries()) {
      const before = committed;
      await page.mouse.click(
        laneBox.x + px(p.bar * TICKS_PER_BAR),
        laneBox.y + LANE_H * (1 - p.value),
      );
      // The gesture commits ONE set_energy_points on release — the
      // undo stack grows by exactly one, and the mirror re-renders
      // the point before the next press reads it.
      await expect.poll(undoCount, { timeout: 10_000 }).toBe(before + 1);
      committed = before + 1;
      await expect(energyPoints).toHaveCount(i + 1);
    }

    // The whole curve landed: the committed points are bar-snapped
    // ticks with the drawn values (valueAtY rounds to millis).
    const ctxDrawn = await ctxQuery();
    const energy = ctxDrawn.project.energy ?? [];
    expect(
      energy.map((p) => p.tick),
      `energy ticks: ${JSON.stringify(energy)}`,
    ).toEqual(CURVE.map((p) => p.bar * TICKS_PER_BAR));
    for (const [i, p] of CURVE.entries()) {
      expect(energy[i].value).toBeCloseTo(p.value, 3);
    }

    // Branch bookkeeping before the fill, and the live branch's
    // arrangement-relevant state (tracks' clips+mutes, sections,
    // energy) for the untouched-check after switching back.
    const before = await listBranches();
    const beforeIds = new Set((before.branches ?? []).map((b) => b.id));
    originalBranch = before.current;
    expect(
      originalBranch,
      "list_branches reports a current branch",
    ).toBeTruthy();
    const liveBefore = await ctxQuery(true);
    const arrangement = (ctx: Ctx) => ({
      tracks: (ctx.project.tracks ?? []).map((t) => ({
        id: t.id,
        clips: (t.clips ?? [])
          .map((c) => ({
            id: c.id,
            type: c.type,
            start: c.start,
            len: c.len,
            muted: c.muted === true,
          }))
          .sort((a, b) => a.id.localeCompare(b.id)),
      })),
      sections: ctx.project.sections ?? [],
      energy: ctx.project.energy ?? [],
    });

    // IN THE UI: press Fill — enabled now that sections + a curve
    // exist; it dispatches fill_from_curve then switch_branch.
    const fill = page.getByTestId("energy-fill");
    await expect(fill).toBeEnabled();
    await fill.click();
    await expect(page.getByTestId("playlist-error")).toHaveCount(0);

    // Exactly one new branch appears and the live branch becomes it —
    // the user lands on the arrangement they just made.
    let after: BranchList = {};
    await expect
      .poll(async () => {
        after = await listBranches();
        return after.branches?.length ?? -1;
      })
      .toBe(beforeIds.size + 1);
    const newIds = (after.branches ?? [])
      .map((b) => b.id)
      .filter((id) => !beforeIds.has(id));
    expect(newIds, "exactly one new branch").toHaveLength(1);
    expect(after.current, "current branch after Fill is the new one").toBe(
      newIds[0],
    );

    // On the new branch: every section exists at its seeded range and
    // the Hook sounds strictly more tracks than the Intro and the
    // Outro — high energy means more active roles.
    const ctxNew = await ctxQuery(true);
    expect(ctxNew.branch?.id).toBe(newIds[0]);
    const sections = ctxNew.project.sections ?? [];
    const sounding = (name: string) => {
      const s = sections.find((x) => x.name === name);
      expect(s, `section "${name}" exists`).toBeTruthy();
      return (ctxNew.project.tracks ?? []).filter((t) =>
        (t.clips ?? []).some(
          (c) => s!.start <= c.start && c.start < s!.end && c.muted !== true,
        ),
      ).length;
    };
    const [intro, hook, outro] = [
      sounding("Intro"),
      sounding("Hook"),
      sounding("Outro"),
    ];
    expect(hook, `Hook ${hook} must out-active Intro ${intro}`).toBeGreaterThan(
      intro,
    );
    expect(hook, `Hook ${hook} must out-active Outro ${outro}`).toBeGreaterThan(
      outro,
    );

    // The fill wrote into the fork only: switching back to the
    // original branch shows the seeded arrangement untouched.
    await engine(page, {
      cmd: "switch_branch",
      args: { branch: originalBranch! },
    });
    const liveAfter = await ctxQuery(true);
    expect(liveAfter.branch?.id).toBe(originalBranch);
    expect(
      arrangement(liveAfter),
      "original branch clips/mutes/sections/energy unchanged",
    ).toEqual(arrangement(liveBefore));
  } finally {
    // Leave the shared engine as found — back on the original branch,
    // no dangling tx, fresh default project for the next spec.
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    if (originalBranch !== undefined) {
      await engine(page, {
        cmd: "switch_branch",
        args: { branch: originalBranch },
      }).catch(() => {});
    }
    await engine(page, { cmd: "new_project", args: {} }).catch(() => {});
  }
});
