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

  it("warns only after both recording tracks have been silent for 30 seconds", () => {
    let heard = updateLastHeard({}, view(0, 0.2, 0));
    expect(silenceWarnings(heard, view(29_999, 0, 0))).toEqual([]);
    expect(silenceWarnings(heard, view(30_000, 0, 0))).toEqual([
      "麥克風和系統音訊已連續 30 秒沒有聲音，請檢查是否靜音或選錯裝置。",
    ]);
    expect(silenceWarnings(heard, view(30_000, 0, 0, true))).toEqual([]);

    for (const active of [view(301_000, 0.3, 0), view(601_000, 0, 0.3)]) {
      heard = updateLastHeard(heard, active);
      expect(silenceWarnings(heard, active)).toEqual([]);
      expect(silenceWarnings(heard, view(active.recordedMs + 29_999, 0, 0))).toEqual([]);
      expect(silenceWarnings(heard, view(active.recordedMs + 30_000, 0, 0))).toHaveLength(1);
    }
  });

  it("uses the existing silence timing when only one track is enabled", () => {
    const mic = { ...view(30_000, 0, 0), tracks: [track("mic", 0)] };
    expect(silenceWarnings({ mic: 0 }, mic)[0]).toContain("麥克風");
    const system = { ...view(299_999, 0, 0), tracks: [track("system", 0)] };
    expect(silenceWarnings({ system: 0 }, system)).toEqual([]);
    expect(silenceWarnings({ system: 0 }, { ...system, recordedMs: 300_000 })[0]).toContain("系統音訊");
    expect(silenceWarnings({}, { ...system, tracks: [] })).toEqual([]);
  });

  it("estimates recording time left", () => {
    expect(hoursLeft(null, 100)).toBeNull();
    expect(hoursLeft(300, 100)).toBe(3);
  });
});
