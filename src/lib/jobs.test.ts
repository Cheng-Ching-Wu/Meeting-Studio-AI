import { describe, expect, it } from "vitest";
import { elapsedMs, formatElapsed, jobLabel, stageLabel } from "./jobs";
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
