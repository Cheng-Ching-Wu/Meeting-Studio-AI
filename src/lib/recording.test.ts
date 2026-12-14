import { describe, expect, it } from "vitest";
import {
  availableChoice,
  choiceFromKey,
  choiceFromSetting,
  choiceKey,
  hoursLeft,
  meterPercent,
  silenceWarnings,
  updateLastHeard,
} from "./recording";
import type { RecordingTrackStatus, RecordingView } from "@/types/backend";

function track(t: "mic" | "system", peak: number): RecordingTrackStatus {
  return {
    track: t,
    device: { id: t, name: t, isDefault: true },
    sampleRate: 48000,
    channels: 2,
    peak,
    rms: peak / 2,
    stats: { frames: 0, filledFrames: 0, gaps: 0, overlaps: 0, chunks: 0 },
    droppedPackets: 0,
    xruns: 0,
    deviceLost: false,
    realtimeDenied: false,
    error: null,
  };
}

function view(recordedMs: number, mic: number, system: number, paused = false): RecordingView {
  return {
    sessionId: "s",
    startedAt: "",
    paused,
    recordedMs,
    tracks: [track("mic", mic), track("system", system)],
    interruption: null,
    diskFreeBytes: null,
    diskLow: false,
    bytesPerHour: 0,
  };
}

describe("recording", () => {
  it("round-trips device choices", () => {
    for (const c of [null, { kind: "default" as const }, { kind: "id" as const, id: "{0.0.1}.{abc}" }]) {
      expect(choiceFromKey(choiceKey(c))).toEqual(c);
    }
    expect(choiceFromSetting(undefined)).toEqual({ kind: "default" });
    expect(choiceFromSetting(null)).toBeNull();
    expect(choiceFromSetting({ kind: "id", id: "" })).toEqual({ kind: "default" });
  });

  it("falls back to the default when a chosen device is gone", () => {
    const devices = { microphones: [{ id: "a", name: "A", isDefault: true }], outputs: [] };
    expect(availableChoice({ kind: "id", id: "a" }, "mic", devices)).toEqual({ kind: "id", id: "a" });
    expect(availableChoice({ kind: "id", id: "b" }, "mic", devices)).toEqual({ kind: "default" });
    expect(availableChoice(null, "mic", devices)).toBeNull();
  });

  it("maps levels to a dBFS meter", () => {
    expect(meterPercent(0)).toBe(0);
    expect(meterPercent(1)).toBe(100);
    expect(meterPercent(0.001)).toBe(0); // -60 dBFS
    expect(meterPercent(0.1)).toBeCloseTo(66.7, 1); // -20 dBFS
  });

  it("warns about a silent microphone after 30 s, system audio after 5 min", () => {
    let heard = updateLastHeard({}, view(0, 0.2, 0));
    heard = updateLastHeard(heard, view(29_000, 0, 0));
    expect(silenceWarnings(heard, view(29_000, 0, 0))).toEqual([]);
    heard = updateLastHeard(heard, view(31_000, 0, 0));
    expect(silenceWarnings(heard, view(31_000, 0, 0))).toHaveLength(1);
    expect(silenceWarnings(heard, view(31_000, 0, 0, true))).toEqual([]);
    heard = updateLastHeard(heard, view(301_000, 0.3, 0));
    const w = silenceWarnings(heard, view(301_000, 0.3, 0));
    expect(w).toHaveLength(1);
    expect(w[0]).toContain("系統音訊");
  });

  it("estimates recording time left", () => {
    expect(hoursLeft(null, 100)).toBeNull();
    expect(hoursLeft(300, 100)).toBe(3);
  });
});
