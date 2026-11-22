import { afterEach, describe, expect, it, vi } from "vitest";
import { pickPaths } from "./pickPath";

const open = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/plugin-dialog", () => ({ open }));

afterEach(() => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  open.mockReset();
});

describe("pickPaths", () => {
  it("returns 'no-dialog' outside Tauri without touching the plugin", async () => {
    await expect(pickPaths("audio")).resolves.toBe("no-dialog");
    await expect(pickPaths("folder")).resolves.toBe("no-dialog");
    expect(open).not.toHaveBeenCalled();
  });

  it("audio: a single picked path becomes a one-item list", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    open.mockResolvedValue("/music/loop.wav");

    await expect(pickPaths("audio")).resolves.toEqual(["/music/loop.wav"]);
    expect(open).toHaveBeenCalledWith({
      multiple: true,
      filters: [{ name: "Audio", extensions: ["wav", "mp3"] }],
    });
  });

  it("audio: several picked paths stay a list", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    open.mockResolvedValue(["/a.wav", "/b.mp3"]);

    await expect(pickPaths("audio")).resolves.toEqual(["/a.wav", "/b.mp3"]);
  });

  it("a cancelled dialog resolves to an empty list", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    open.mockResolvedValue(null);

    await expect(pickPaths("audio")).resolves.toEqual([]);
    await expect(pickPaths("folder")).resolves.toEqual([]);
  });

  it("folder: opens a directory picker", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    open.mockResolvedValue("/samples");

    await expect(pickPaths("folder")).resolves.toEqual(["/samples"]);
    expect(open).toHaveBeenCalledWith({ directory: true });
  });
});
