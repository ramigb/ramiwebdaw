import { describe, expect, it } from "vitest";
import { actionForCmd, DispatchError, uiError } from "./uiError";

describe("uiError", () => {
  it("starts with a plain sentence naming what the person tried", () => {
    const e = uiError("rename the track", {
      code: "invalid_args",
      message: 'unknown track "t-9"',
    });
    expect(e.text.startsWith("Couldn't rename the track.")).toBe(true);
  });

  it("maps each core code to its plain next step", () => {
    const expect_ = (code: string, step: string) =>
      expect(uiError("x", { code, message: "raw" }).text).toContain(step);
    expect_("invalid_args", "Check the value and try again.");
    expect_("not_found", "It may have been removed — click it again.");
    expect_(
      "tx_open",
      "Another change (maybe the agent) is still in progress — wait a moment and try again.",
    );
    expect_("engine_required", "That needs the app's audio engine.");
    expect_("engine_busy", "The audio engine is busy — wait a moment and try again.");
    expect_("audio_device_unavailable", "Check Settings → Output device.");
    expect_("no_audio_device", "Check Settings → Output device.");
    expect_("audio_not_synced", "import it again.");
    expect_("unsupported_audio", "Only WAV and MP3 files work");
    expect_("audio_decode", "only WAV and MP3 files work.");
    expect_("io", "Check the file or folder path and try again.");
    expect_("job_busy", "Another job is still running");
    expect_("model_missing", "Download the model first");
    expect_("ml_error", "check Settings → AI models.");
    expect_("sidechain_cycle", "feed the strip back into itself");
    expect_("recording_in_progress", "A recording is already running");
    expect_("recording_did_not_stop", "Try stopping the recording again.");
    expect_("calibration_no_onset", "No click was heard");
    expect_("no_tx", "The change was interrupted");
    expect_("no_project_path", "save it first.");
    expect_("invalid_snapshot", "couldn't be read.");
    expect_("invalid_version", "update the app.");
    expect_("invalid_updates", "couldn't be merged");
    expect_("loro", "project document failed");
    expect_("bad_tag", "Try again.");
    expect_("unknown_tool", "restart the app.");
  });

  it("falls back to an undo hint for an unknown code or no code", () => {
    for (const err of [
      { code: "brand_new_code", message: "raw" },
      { message: "no code here" },
      new Error("boom"),
    ]) {
      expect(uiError("x", err).text).toContain(
        "Try again; if it keeps failing, undo the last change (Ctrl+Z).",
      );
    }
  });

  it("never leaks JSON / ids / snake_case / 'Valid:' agent-speak into text", () => {
    const raw = [
      'bpm must be between 40 and 300 (got {"bpm":500}). Example: {"bpm":120}',
      'invalid_args: field length_ticks missing. Valid pattern ids: p-1, p-2',
      'the "vibe" mode needs the local CLAP model — call download_model {"name":"clap"}',
      'unknown audio_id "gone.wav" — valid audio_ids: [a-1]',
    ];
    for (const message of raw) {
      const e = uiError("change it", { code: "invalid_args", message });
      expect(e.text).not.toContain("{");
      expect(e.text).not.toContain('"');
      expect(e.text).not.toContain("_");
      expect(e.detail).toBe(message);
    }
  });

  it("appends the core's first sentence only when it is already human", () => {
    const appended = uiError("set the tempo", {
      code: "invalid_args",
      message: 'bpm must be between 40 and 300 (got 500). Example: {"bpm":120}',
    });
    expect(appended.text).toContain("bpm must be between 40 and 300 (got 500).");
    expect(appended.text).not.toContain("Example");

    const long = `${"a".repeat(141)}`;
    for (const message of [
      'has quotes "id" inside',
      "mentions field length_ticks in it",
      "Valid tracks: t-1, t-2",
      long,
      "first line. Second line has length_ticks inside.",
    ]) {
      const e = uiError("x", { code: "invalid_args", message });
      expect(e.text).not.toContain(message);
      expect(e.detail).toBe(message);
    }
  });

  it("takes an Error, a string, a DispatchResult, or anything", () => {
    expect(uiError("x", new Error("plain failure")).detail).toBe("plain failure");
    expect(uiError("x", new Error("plain failure")).text).toContain(
      "plain failure.",
    );
    const str = uiError("x", "string failure");
    expect(str.detail).toBe("string failure");
    const dr = uiError("x", {
      ok: false,
      error: { code: "tx_open", message: "cannot run while transaction" },
    });
    expect(dr.text).toContain("wait a moment");
    expect(dr.detail).toBe("cannot run while transaction");
    for (const weird of [42, null, undefined, { weird: true }]) {
      const e = uiError("x", weird);
      expect(e.text.startsWith("Couldn't x.")).toBe(true);
      expect(typeof e.detail).toBe("string");
    }
  });

  it("reads the code off a DispatchError thrown by a command helper", () => {
    const e = uiError(
      "import the audio",
      new DispatchError("tx_open", "cannot run while transaction is open"),
    );
    expect(e.text).toContain("wait a moment");
    expect(e.detail).toBe("cannot run while transaction is open");
  });
});

describe("actionForCmd", () => {
  it("turns wire command names into what the person tried", () => {
    expect(actionForCmd("set_track_volume")).toBe("set the track volume");
    expect(actionForCmd("add_effect")).toBe("add the effect");
    expect(actionForCmd("toggle_step")).toBe("toggle the step");
    expect(actionForCmd("fill_from_curve")).toBe("fill from the energy curve");
    expect(actionForCmd("hum_to_notes")).toBe("turn the hum into notes");
    expect(actionForCmd("something_weird")).toBe("apply the change");
  });
});
