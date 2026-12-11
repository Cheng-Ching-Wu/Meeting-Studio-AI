import { describe, expect, it } from "vitest";
import { formatBytes, formatClock, formatDurationLong, orUnknown, UNKNOWN } from "./format";

describe("formatBytes", () => {
  it("formats binary units", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(6439305216)).toBe("6.0 GB");
  });
  it("never invents a value", () => {
    expect(formatBytes(null)).toBe(UNKNOWN);
    expect(formatBytes(undefined)).toBe(UNKNOWN);
    expect(formatBytes(-1)).toBe(UNKNOWN);
    expect(formatBytes(Number.NaN)).toBe(UNKNOWN);
  });
});

describe("durations", () => {
  it("clock", () => {
    expect(formatClock(0)).toBe("00:00");
    expect(formatClock(65_000)).toBe("01:05");
    expect(formatClock(7_200_000)).toBe("2:00:00");
  });
  it("long", () => {
    expect(formatDurationLong(0)).toBe("0 分鐘");
    expect(formatDurationLong(45 * 60_000)).toBe("45 分鐘");
    expect(formatDurationLong(120 * 60_000)).toBe("2 小時");
    expect(formatDurationLong(125 * 60_000)).toBe("2 小時 5 分");
  });
});

describe("orUnknown", () => {
  it("maps empty values to 無法偵測", () => {
    expect(orUnknown(null)).toBe(UNKNOWN);
    expect(orUnknown("")).toBe(UNKNOWN);
    expect(orUnknown("Ada")).toBe("Ada");
    expect(orUnknown(10, (n) => `${n} 核`)).toBe("10 核");
  });
});
