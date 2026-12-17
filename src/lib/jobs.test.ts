import { describe, expect, it } from "vitest";
import { addSample, elapsedMs, formatElapsed, formatRemaining, jobLabel, remainingMs, stageLabel, type ProgressSample } from "./jobs";
import type { JobView } from "@/types/backend";

const base: JobView = {
  id: "j", kind: "model_download", status: "running", stage: "download", progress: 0.5, meetingId: null, meetingTitle: null, modelId: "asr-small",
  errorCode: null, errorMessage: null, attempts: 1, createdAt: "2026-12-11T08:00:00Z", startedAt: "2026-12-11T08:00:00Z", finishedAt: null,
};

describe("jobs", () => {
  it("measures running jobs until now and finished jobs until they ended", () => {
    expect(elapsedMs(base, Date.parse("2026-12-11T08:01:30Z"))).toBe(90_000);
    expect(elapsedMs({ ...base, status: "succeeded", finishedAt: "2026-12-11T08:00:05Z" })).toBe(5_000);
    expect(elapsedMs({ ...base, status: "queued", startedAt: null })).toBeNull();
    // Interrupted: no end time is known, so no duration is claimed.
    expect(elapsedMs({ ...base, status: "interrupted" })).toBeNull();
  });

  it("formats durations and stages", () => {
    expect(formatElapsed(42_000)).toBe("42 秒");
    expect(formatElapsed(125_000)).toBe("2 分 5 秒");
    expect(formatElapsed(3_725_000)).toBe("1 小時 2 分");
    expect(stageLabel("verify")).toBe("校驗檔案");
    expect(stageLabel("embeddings")).toBe("講者分離");
    expect(stageLabel("something-new")).toBe("something-new");
    expect(stageLabel(null)).toBeNull();
  });
});

describe("jobLabel", () => {
  it("tells a data move apart from a backup", () => {
    expect(jobLabel({ ...base, kind: "backup" })).toBe("備份");
    expect(jobLabel({ ...base, kind: "backup", isRelocate: true })).toBe("搬移資料");
  });
});

describe("remaining time", () => {
  const run = (points: [number, number][]) =>
    points.reduce<ProgressSample[]>((acc, [t, p]) => addSample(acc, { t: t * 1000, p }), []);

  it("projects the recent rate onto the rest of the work", () => {
    // 10% in 20 s, so 60% left takes 120 s; 5 s have passed since.
    const s = run([[0, 0.3], [10, 0.35], [20, 0.4]]);
    expect(remainingMs(s, 25_000)).toBeCloseTo(115_000, 3);
    expect(remainingMs(s, 500_000)).toBe(0);
  });

  it("waits for enough history and movement", () => {
    expect(remainingMs(run([[0, 0.1]]), 1000)).toBeNull();
    expect(remainingMs(run([[0, 0.1], [5, 0.2]]), 5000)).toBeNull();
    expect(remainingMs(run([[0, 0.1], [30, 0.101]]), 30_000)).toBeNull();
  });

  it("forgets old history and restarts when progress goes back", () => {
    const s = run([[0, 0.1], [50, 0.2], [100, 0.3], [150, 0.4]]);
    expect(s.map((x) => x.t / 1000)).toEqual([50, 100, 150]);
    expect(run([[0, 0.5], [10, 0.6], [20, 0.1]])).toEqual([{ t: 20_000, p: 0.1 }]);
    expect(run([[0, 0.5], [10, 0.5]])).toHaveLength(1);
  });

  it("formats rounded up", () => {
    expect(formatRemaining(null)).toBeNull();
    expect(formatRemaining(30_000)).toBe("不到 1 分鐘");
    expect(formatRemaining(61_000)).toBe("約 2 分鐘");
    expect(formatRemaining(3_660_000)).toBe("約 1 小時 1 分");
  });
});
