import { afterEach, describe, expect, it, vi } from "vitest";
import { pickPaths, pickSavePath } from "./pickPath";

const open = vi.hoisted(() => vi.fn());
const save = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/plugin-dialog", () => ({ open, save }));

const TASTE_FILTER = { name: "Taste profile", extensions: ["taste"] };

afterEach(() => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  open.mockReset();
  save.mockReset();
});

describe("pickPaths", () => {
  it("returns 'no-dialog' outside Tauri without touching the plugin", async () => {
    await expect(pickPaths("audio")).resolves.toBe("no-dialog");
    await expect(pickPaths("folder")).resolves.toBe("no-dialog");
    await expect(pickPaths("taste")).resolves.toBe("no-dialog");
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
    await expect(pickPaths("taste")).resolves.toEqual([]);
  });

  it("folder: opens a directory picker", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    open.mockResolvedValue("/samples");

    await expect(pickPaths("folder")).resolves.toEqual(["/samples"]);
    expect(open).toHaveBeenCalledWith({ directory: true });
  });

  it("taste: opens a single-file picker filtered to .taste", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    open.mockResolvedValue("/profiles/sam.taste");

    await expect(pickPaths("taste")).resolves.toEqual(["/profiles/sam.taste"]);
    expect(open).toHaveBeenCalledWith({ filters: [TASTE_FILTER] });
  });
});

describe("pickSavePath", () => {
  it("returns 'no-dialog' outside Tauri without touching the plugin", async () => {
    await expect(pickSavePath("my.taste")).resolves.toBe("no-dialog");
    expect(save).not.toHaveBeenCalled();
  });

  it("opens a save dialog seeded with the default name and .taste filter", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    save.mockResolvedValue("/out/my.taste");

    await expect(pickSavePath("my.taste")).resolves.toBe("/out/my.taste");
    expect(save).toHaveBeenCalledWith({
      defaultPath: "my.taste",
      filters: [TASTE_FILTER],
    });
  });

  it("a cancelled save dialog resolves to null", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    save.mockResolvedValue(null);

    await expect(pickSavePath("my.taste")).resolves.toBeNull();
  });
});
