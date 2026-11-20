import { cleanup, render, waitFor } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import App from "./App";
import { FakeTransport } from "./transport/fake";

afterEach(cleanup);

const BAR = 3840;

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

describe("app with audio tracks + sections", () => {
  it("app renders a project with an audio track, audio clip and sections without throwing", async () => {
    const transport = new FakeTransport();
    const { track_id } = await dispatch(transport, {
      cmd: "add_track",
      args: { kind: "audio" },
    });
    const track = track_id as string;
    const audio = transport.seedAudio({
      name: "amen.wav",
      sample_rate: 44100,
      channels: 2,
      frames: 44100,
    });
    const { clip_id } = await dispatch(transport, {
      cmd: "add_audio_clip",
      args: { track, audio, start: 0, len: 2 * BAR },
    });
    const s1 = (
      await dispatch(transport, {
        cmd: "add_section",
        args: { name: "Intro", start: 0, end: 2 * BAR },
      })
    ).section_id as string;
    const s2 = (
      await dispatch(transport, {
        cmd: "add_section",
        args: { name: "Drop", start: 2 * BAR, end: 6 * BAR },
      })
    ).section_id as string;

    const { getByTestId } = render(() => <App transport={transport} />);
    await dispatch(transport, { cmd: "show", args: { view: "playlist" } });
    await waitFor(() => getByTestId("playlist"));

    // The audio clip block and both section blocks are in the DOM.
    const clip = getByTestId(`playlist-clip-${clip_id}`);
    expect(clip.getAttribute("data-kind")).toBe("audio");
    expect(clip.textContent).toContain("amen.wav");
    expect(getByTestId(`playlist-section-${s1}`).textContent).toContain(
      "Intro",
    );
    expect(getByTestId(`playlist-section-${s2}`).textContent).toContain(
      "Drop",
    );
    expect(getByTestId(`playlist-lane-${track}`)).toBeTruthy();
    expect(getByTestId(`track-mute-${track}`)).toBeTruthy();

    // Focusing the audio track must not crash the pattern editors —
    // Steps and the instrument panel show an "audio track" state
    // instead of instrument rows/params.
    await dispatch(transport, {
      cmd: "show",
      args: { view: "steps", target: track },
    });
    await waitFor(() => getByTestId("step-seq-audio"));
    await waitFor(() => getByTestId("instrument-audio-hint"));
    expect(getByTestId("instrument-track").textContent).toBe("Audio");
  });
});
