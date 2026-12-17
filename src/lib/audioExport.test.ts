import { describe, expect, it } from "vitest";
import { contentChoices, estimatedBytes, filesFor, outputName, totalBytes } from "./audioExport";
import type { AudioExportOptions, AudioFileInfo } from "@/types/backend";

const file = (over: Partial<AudioFileInfo> = {}): AudioFileInfo => ({
  label: null, stem: "2026-12-17 週會", extension: "flac", codec: "flac", sizeBytes: 400_000_000, durationMs: 3_600_000, missing: false, ...over,
});

describe("audio export", () => {
  it("offers what the meeting has", () => {
    const recording: AudioExportOptions = { full: file(), tracks: [file({ label: "麥克風" }), file({ label: "系統聲音" })] };
    expect(contentChoices(recording)).toEqual(["full", "tracks"]);
    expect(filesFor(recording, "tracks")).toHaveLength(2);
    const tracksOnly: AudioExportOptions = { full: null, tracks: [file({ label: "1_A" })] };
    expect(contentChoices(tracksOnly)).toEqual(["tracks"]);
    expect(filesFor(tracksOnly, "full")).toEqual([]);
  });

  it("names and sizes the output", () => {
    expect(outputName(file(), "original")).toBe("2026-12-17 週會.flac");
    expect(outputName(file(), "m4a")).toBe("2026-12-17 週會.m4a");
    expect(estimatedBytes(file(), "original", 128)).toBe(400_000_000);
    // One hour at 128 kbps is 57.6 MB.
    expect(estimatedBytes(file(), "mp3", 128)).toBe(57_600_000);
    expect(estimatedBytes(file({ durationMs: null }), "mp3", 128)).toBeNull();
    expect(totalBytes([file(), file()], "mp3", 192)).toBe(172_800_000);
    expect(totalBytes([file(), file({ sizeBytes: null })], "original", 128)).toBeNull();
  });
});
