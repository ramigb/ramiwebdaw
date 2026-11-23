import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@solidjs/testing-library";
import { afterEach, describe, expect, it, vi } from "vitest";
import ExportPanel from "./ExportPanel";
import { createMirror } from "./store";
import { FakeTransport } from "./transport/fake";
import type { DispatchResult } from "./transport";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

// The mirror is created ONCE inside the render callback — passing
// `context={createMirror(t)}` inlines the call into the prop getter and
// every props.context read would build a fresh mirror (a get_context
// storm). Same discipline as BranchPicker.test.tsx's renderPicker.
const panel = (t: FakeTransport) =>
  render(() => {
    const context = createMirror(t);
    return <ExportPanel transport={t} context={context} />;
  });

const openExport = async () => {
  fireEvent.click(screen.getByRole("button", { name: "Export mix" }));
  await screen.findByTestId("export-popover");
};

const exportCalls = (dispatch: { mock: { calls: unknown[][] } }) =>
  dispatch.mock.calls.filter(
    ([c]) => (c as { cmd?: string }).cmd === "export_mix",
  );

/** The core's exact refusal for a relative export path on an unsaved
 * project (crates/headless dispatch.rs `export_target`). The fake does
 * not model it, so the test feeds the wire reply itself. */
const UNSAVED_REPLY: DispatchResult = {
  ok: false,
  error: {
    code: "invalid_args",
    message:
      "an unsaved project has no exports dir — pass an absolute .wav path or call save_project first",
  },
};

describe("ExportPanel", () => {
  it("opens_from_the_top_bar_button_and_closes_on_escape", async () => {
    const t = new FakeTransport();
    panel(t);
    await openExport();
    expect(screen.getByTestId("export-popover")).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByTestId("export-popover")).toBeNull(),
    );
  });

  it("defaults_to_song_48khz_24bit_and_the_project_name_slug", async () => {
    const t = new FakeTransport();
    panel(t);
    await openExport();
    expect(
      (screen.getByRole("radio", { name: "Song" }) as HTMLInputElement).checked,
    ).toBe(true);
    expect(
      (screen.getByRole("radio", { name: "48 kHz" }) as HTMLInputElement)
        .checked,
    ).toBe(true);
    expect(
      (screen.getByRole("radio", { name: "24-bit" }) as HTMLInputElement)
        .checked,
    ).toBe(true);
    // The fake's default project is "Untitled" → "untitled.wav".
    await waitFor(() =>
      expect(
        (screen.getByTestId("export-name") as HTMLInputElement).value,
      ).toBe("untitled.wav"),
    );
    expect(screen.getByRole("button", { name: "Export WAV" })).toBeTruthy();
  });

  it("dispatches_export_mix_with_the_chosen_options_and_a_relative_wav_path", async () => {
    const t = new FakeTransport();
    // A loop region up front so the Loop radio is enabled.
    await t.dispatch({ cmd: "set_loop", args: { start: 0, end: 7680 } });
    const dispatch = vi.spyOn(t, "dispatch");
    panel(t);
    await openExport();
    await waitFor(() =>
      expect(
        (screen.getByRole("radio", { name: "Loop" }) as HTMLInputElement)
          .disabled,
      ).toBe(false),
    );
    fireEvent.click(screen.getByRole("radio", { name: "Loop" }));
    fireEvent.click(screen.getByRole("radio", { name: "44.1 kHz" }));
    fireEvent.click(screen.getByRole("radio", { name: "16-bit" }));
    // A bare name gets ".wav" appended — the dispatch stays relative.
    fireEvent.input(screen.getByTestId("export-name"), {
      target: { value: "my-beat" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Export WAV" }));
    await waitFor(() => expect(exportCalls(dispatch)).toHaveLength(1));
    expect(exportCalls(dispatch)[0][0]).toEqual({
      cmd: "export_mix",
      args: {
        path: "my-beat.wav",
        span: "loop",
        sample_rate: 44100,
        bit_depth: 16,
      },
    });
  });

  it("mp3 format sends bitrate_kbps and an .mp3 path, no bit_depth", async () => {
    const t = new FakeTransport();
    const dispatch = vi.spyOn(t, "dispatch");
    panel(t);
    await openExport();

    // The Format select swaps bit depth for Bitrate (320 default) and
    // renames the file + button to the new extension.
    fireEvent.change(screen.getByTestId("export-format"), {
      target: { value: "mp3" },
    });
    expect(screen.queryByTestId("export-depth")).toBeNull();
    const bitrate = screen.getByTestId("export-bitrate") as HTMLSelectElement;
    expect(bitrate.value).toBe("320");
    await waitFor(() =>
      expect(
        (screen.getByTestId("export-name") as HTMLInputElement).value,
      ).toBe("untitled.mp3"),
    );

    fireEvent.click(screen.getByRole("button", { name: "Export MP3" }));
    await waitFor(() => expect(exportCalls(dispatch)).toHaveLength(1));
    expect(exportCalls(dispatch)[0][0]).toEqual({
      cmd: "export_mix",
      args: {
        path: "untitled.mp3",
        span: "song",
        sample_rate: 48000,
        bitrate_kbps: 320,
      },
    });
    await screen.findByTestId("export-result");
    const written = await screen.findByRole("textbox", {
      name: "Exported file path",
    });
    expect(written.textContent).toBe("untitled.mp3");

    // A typed wrong extension is replaced, never kept.
    fireEvent.input(screen.getByTestId("export-name"), {
      target: { value: "my-beat.wav" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Export MP3" }));
    await waitFor(() => expect(exportCalls(dispatch)).toHaveLength(2));
    expect(exportCalls(dispatch)[1][0]).toEqual({
      cmd: "export_mix",
      args: {
        path: "my-beat.mp3",
        span: "song",
        sample_rate: 48000,
        bitrate_kbps: 320,
      },
    });
  });

  it("shows_the_written_path_seconds_and_peak_on_success", async () => {
    const t = new FakeTransport();
    panel(t);
    await openExport();
    fireEvent.click(screen.getByRole("button", { name: "Export WAV" }));
    const result = await screen.findByTestId("export-result");
    expect(result.textContent).toContain("Saved to");
    // The fake echoes the requested relative path back — PathText
    // keeps the whole path in the DOM and on the title, the tail
    // span holding the file's name.
    const field = await screen.findByRole("textbox", {
      name: "Exported file path",
    });
    expect(field.textContent).toBe("untitled.wav");
    expect(field.title).toBe("untitled.wav");
    expect(field.querySelector(".path-tail")?.textContent).toBe(
      "untitled.wav",
    );
    // The fake renders a 2 s clip at −6 dBFS.
    expect(screen.getByTestId("export-stats").textContent).toContain(
      "peak -6.0 dB",
    );
  });

  it("no_project_error_shows_the_save_hint_not_the_raw_text", async () => {
    const t = new FakeTransport();
    const real = t.dispatch.bind(t);
    vi.spyOn(t, "dispatch").mockImplementation((cmd, opts) =>
      (cmd as { cmd?: string }).cmd === "export_mix"
        ? Promise.resolve(UNSAVED_REPLY)
        : real(cmd, opts),
    );
    panel(t);
    await openExport();
    fireEvent.click(screen.getByRole("button", { name: "Export WAV" }));
    const block = await screen.findByTestId("export-save-first");
    expect(block.textContent).toContain(
      "Save the project first — exports go into its exports/ folder",
    );
    // The raw wire message never lands on screen: no code, no
    // save_project command name, no JSON.
    expect(block.textContent).not.toMatch(/save_project|invalid_args|[{}"]/);
    expect(screen.getByRole("button", { name: "Save project…" })).toBeTruthy();
  });

  it("save_project_then_retries_the_export_and_shows_the_silent_note", async () => {
    const t = new FakeTransport();
    let exports = 0;
    const dispatch = vi.spyOn(t, "dispatch").mockImplementation((cmd) => {
      const name = (cmd as { cmd?: string }).cmd;
      if (name === "export_mix") {
        exports += 1;
        return Promise.resolve(
          exports === 1
            ? UNSAVED_REPLY
            : ({
                ok: true,
                value: {
                  path: "/tmp/proj/exports/untitled.wav",
                  frames: 96000,
                  seconds: 2,
                  sample_rate: 48000,
                  bit_depth: 24,
                  peak_db: null,
                },
                changed: false,
              } satisfies DispatchResult),
        );
      }
      if (name === "save_project") {
        return Promise.resolve({
          ok: true,
          value: { path: "/tmp/proj" },
          changed: true,
        } satisfies DispatchResult);
      }
      return Promise.resolve(UNSAVED_REPLY);
    });
    panel(t);
    await openExport();
    fireEvent.click(screen.getByRole("button", { name: "Export WAV" }));
    await screen.findByTestId("export-save-first");
    // Outside Tauri the pick button reveals the docked inline field.
    fireEvent.click(screen.getByTestId("export-save-pick"));
    fireEvent.input(
      await screen.findByRole("textbox", { name: "Project folder" }),
      { target: { value: "/tmp/proj" } },
    );
    fireEvent.click(screen.getByRole("button", { name: "Save project" }));
    // save_project went out with the typed folder, then the export ran
    // again — the person never clicks Export WAV twice.
    await waitFor(() =>
      expect(
        dispatch.mock.calls.some(
          ([c]) =>
            (c as { cmd?: string }).cmd === "save_project" &&
            (c as { args?: { path?: string } }).args?.path === "/tmp/proj",
        ),
      ).toBe(true),
    );
    await waitFor(() => expect(exports).toBe(2));
    const result = await screen.findByTestId("export-result");
    const field = await screen.findByRole("textbox", {
      name: "Exported file path",
    });
    expect(field.textContent).toBe("/tmp/proj/exports/untitled.wav");
    expect(result.textContent).toContain("Saved to");
    // peak_db null → the silence note, never "peak null dB".
    await screen.findByText(
      "The mix is silent — nothing is playing in this range",
    );
    expect(screen.getByTestId("export-stats").textContent).not.toContain(
      "null",
    );
  });

  it("loop_radio_is_disabled_without_a_loop_region", async () => {
    const t = new FakeTransport();
    panel(t);
    await openExport();
    const loop = screen.getByRole("radio", {
      name: "Loop",
    }) as HTMLInputElement;
    expect(loop.disabled).toBe(true);
    expect(screen.getByTestId("export-loop-hint").textContent).toBe(
      "Set a loop on the ruler first",
    );
  });
});
