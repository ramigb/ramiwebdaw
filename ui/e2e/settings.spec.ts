import { expect, test, type Page } from "@playwright/test";
import { cleanup, engine, expectNoRawError } from "./firstTime.helpers";

// M16 story (done-when "Complete Settings"): a first-time user opens
// the docked Settings panel from the transport bar and changes every
// kind of setting the panel offers — a buffer size, a sample folder
// (added, then removed), and the MCP server switch — and each step
// lands in the engine's own replies (list_audio_devices /
// list_library_folders / get_mcp_server), never just in the mirror.
//
// Settings persist in the host's settings.json (RDAW_SETTINGS_DIR is
// a fresh target dir per run): the story still restores what it
// changed in finally — buffer back to 256, the folder it added
// removed, MCP off — so the shared headless is left as found.
//
// The headless ws URL must match playwright.config.ts's VITE_RDAW_WS —
// the app's own transport resolves the same value.
const M16_SCREEN_DIR = "test-results/screens/M16";

async function shotM16(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: `${M16_SCREEN_DIR}/${name}.png` });
}

/** This spec's own fixtures dir — a real folder that exists on disk,
 * the same one the fixture generators live in. */
const FIXTURES_DIR = decodeURIComponent(
  new URL("./fixtures", import.meta.url).pathname,
);

interface AudioDevicesReply {
  buffer_size?: unknown;
  sample_rate?: unknown;
}
interface FoldersReply {
  folders?: unknown;
}
interface McpReply {
  enabled?: unknown;
  url?: unknown;
}

test("first-time story: set every kind of item in the Settings panel", async ({
  page,
}) => {
  test.setTimeout(90_000);
  // The canonical spelling the core stored for the fixtures dir —
  // tracked so finally can always remove it.
  let addedFolder: string | null = null;
  try {
    await page.goto("/");
    await engine(page, { cmd: "end_tx", args: {} }).catch(() => {});
    await engine(page, { cmd: "new_project", args: {} });
    // Settings persist in the host's settings.json: start from the
    // known values even if an earlier run crashed mid-story.
    await engine(page, {
      cmd: "set_audio_config",
      args: { sample_rate: 48000, buffer_size: 256 },
    }).catch(() => {});
    await engine(page, {
      cmd: "set_mcp_server",
      args: { enabled: false },
    }).catch(() => {});
    const pre = (await engine(page, {
      query: "list_library_folders",
      args: {},
    }).catch(() => ({}) as unknown)) as FoldersReply;
    for (const f of Array.isArray(pre.folders) ? pre.folders : []) {
      if (typeof f === "string" && f.endsWith("/fixtures")) {
        await engine(page, {
          cmd: "remove_library_folder",
          args: { path: f },
        }).catch(() => {});
      }
    }
    await page.goto("/");

    // Settings opens from the gear in the transport bar.
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    const panel = page.getByTestId("settings-panel");
    await expect(panel).toBeVisible();
    // The full §6.9 row set is visible, top to bottom.
    await expect(page.getByTestId("audio-device-select")).toBeVisible();
    await expect(page.getByTestId("input-device-select")).toBeVisible();
    await expect(page.getByTestId("sample-rate-select")).toBeVisible();
    await expect(page.getByTestId("buffer-size-select")).toBeVisible();
    await expect(page.getByTestId("latency-offset-input")).toBeVisible();
    await expect(page.getByTestId("sample-folder-input")).toBeVisible();
    await expect(page.getByTestId("mcp-toggle")).toBeVisible();
    await shotM16(page, "settings-01-panel");
    await expectNoRawError(page);

    // Buffer size: 256 → 512 through the select. On this audio-less
    // build the reply is applied:false — the calm "Saved" note, never
    // an error — and the engine reports 512 back.
    const buffer = page.getByTestId("buffer-size-select");
    await expect(buffer).toHaveValue("256");
    await buffer.selectOption("512");
    await expect(page.getByTestId("audio-config-saved")).toHaveText(
      "Saved — applies when an audio output is running",
    );
    await expect
      .poll(async () => {
        const v = (await engine(page, {
          query: "list_audio_devices",
          args: {},
        })) as AudioDevicesReply;
        return v.buffer_size;
      })
      .toBe(512);
    await expect(buffer).toHaveValue("512");
    await shotM16(page, "settings-02-buffer-512");
    await expectNoRawError(page);

    // Sample folders: type the fixtures dir, Add folder — the engine's
    // canonicalized spelling is what the row (and its Remove button)
    // shows.
    await page.getByTestId("sample-folder-input").fill(FIXTURES_DIR);
    await page.getByTestId("sample-folder-add").click();
    await expect
      .poll(async () => {
        const v = (await engine(page, {
          query: "list_library_folders",
          args: {},
        })) as FoldersReply;
        const folders = Array.isArray(v.folders) ? v.folders : [];
        addedFolder =
          folders.find(
            (f): f is string =>
              typeof f === "string" && f.endsWith("/fixtures"),
          ) ?? null;
        return addedFolder;
      })
      .not.toBeNull();
    const folderPath = addedFolder!;
    const removeButton = page.getByRole("button", {
      name: `Remove folder ${folderPath}`,
    });
    await expect(removeButton).toBeVisible();

    // The row elides the path's START — the last segment stays fully
    // visible inside the row's path element while the DOM text is the
    // full path.
    const folderTail = page
      .getByTestId("sample-folders")
      .locator(".path-tail", { hasText: "/fixtures" });
    await expect(folderTail).toHaveText("/fixtures");
    const folderPathEl = folderTail.locator("..");
    await expect(folderPathEl).toHaveText(folderPath);
    const folderTailBox = await folderTail.boundingBox();
    const folderPathBox = await folderPathEl.boundingBox();
    expect(folderTailBox!.width).toBeGreaterThan(0);
    expect(folderTailBox!.x).toBeGreaterThanOrEqual(folderPathBox!.x - 0.5);
    expect(folderTailBox!.x + folderTailBox!.width).toBeLessThanOrEqual(
      folderPathBox!.x + folderPathBox!.width + 0.5,
    );
    await shotM16(page, "settings-03-folder-added");
    await expectNoRawError(page);

    // The same row's own X removes it — the engine's list shrinks.
    await removeButton.click();
    await expect
      .poll(async () => {
        const v = (await engine(page, {
          query: "list_library_folders",
          args: {},
        })) as FoldersReply;
        const folders = Array.isArray(v.folders) ? v.folders : [];
        return folders.includes(folderPath);
      })
      .toBe(false);
    addedFolder = null;
    await shotM16(page, "settings-04-folder-removed");

    // MCP server: one checkbox turns a real server on. The url reads
    // http://127.0.0.1:<port>/mcp in a copyable field, the token stays
    // masked behind Show, and the engine agrees it is on.
    await page.getByTestId("mcp-toggle").click();
    await expect
      .poll(async () => {
        const v = (await engine(page, {
          query: "get_mcp_server",
          args: {},
        })) as McpReply;
        return v.enabled;
      })
      .toBe(true);
    await expect(page.getByTestId("mcp-url")).toHaveValue(
      /^http:\/\/127\.0\.0\.1:\d+\/mcp$/,
    );
    await expect(
      page.getByRole("button", { name: "Copy MCP url" }),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Copy MCP token" }),
    ).toBeVisible();
    await expect(page.getByTestId("mcp-token")).toHaveValue(/^•+$/);
    // Revealing the url/token rows scrolls the token field into view —
    // it isn't sliced by the panel's bottom edge.
    await expect(page.getByTestId("mcp-token")).toBeInViewport({ ratio: 1 });
    await shotM16(page, "settings-05-mcp-on");
    await expectNoRawError(page);

    // And off again — the switch is how a first-time user leaves it.
    await page.getByTestId("mcp-toggle").click();
    await expect
      .poll(async () => {
        const v = (await engine(page, {
          query: "get_mcp_server",
          args: {},
        })) as McpReply;
        return v.enabled;
      })
      .toBe(false);
    await expect(page.getByTestId("mcp-off")).toHaveText(
      "Off — turn on to let Claude Code or another MCP client control this project",
    );
    await shotM16(page, "settings-06-mcp-off");
    await expectNoRawError(page);
  } finally {
    // Leave the shared headless as found — settings persist on this
    // host, so restore every value the story touched.
    await engine(page, {
      cmd: "set_audio_config",
      args: { sample_rate: 48000, buffer_size: 256 },
    }).catch(() => {});
    if (addedFolder !== null) {
      await engine(page, {
        cmd: "remove_library_folder",
        args: { path: addedFolder },
      }).catch(() => {});
    }
    await engine(page, {
      cmd: "set_mcp_server",
      args: { enabled: false },
    }).catch(() => {});
    await cleanup(page).catch(() => {});
  }
});
