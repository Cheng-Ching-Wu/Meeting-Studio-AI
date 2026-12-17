import { describe, expect, it } from "vitest";
import { jobRoute, miniJobs, outcome, progressPercent } from "./miniWindow";
import type { JobView } from "@/types/backend";

const job = (id: string, over: Partial<JobView> = {}): JobView => ({
  id, kind: "transcribe", status: "running", stage: null, progress: null, meetingId: null, meetingTitle: null, modelId: null,
  errorCode: null, errorMessage: null, attempts: 1, createdAt: "2026-12-17T08:00:00Z", startedAt: null, finishedAt: null, ...over,
});

describe("miniWindow", () => {
  it("lists running jobs before queued ones, two at most", () => {
    const jobs = [
      job("q1", { status: "queued" }),
      job("r1"),
      job("done", { status: "succeeded" }),
      job("q2", { status: "queued" }),
      job("r2"),
    ];
    const m = miniJobs(jobs);
    expect(m.rows.map((j) => j.id)).toEqual(["r1", "r2"]);
    expect(m.more).toBe(2);
    expect(m.total).toBe(4);
    expect(miniJobs([job("q1", { status: "queued" })])).toEqual({ rows: [jobs[0]], more: 0, total: 1 });
    expect(miniJobs([job("x", { status: "failed" })]).total).toBe(0);
  });

  it("opens the meeting, the models page or the overview", () => {
    expect(jobRoute(job("a", { meetingId: "m1" }))).toBe("/meetings/m1");
    expect(jobRoute(job("b", { kind: "model_download", modelId: "asr" }))).toBe("/models");
    expect(jobRoute(job("c", { kind: "backup" }))).toBe("/settings");
    expect(jobRoute(job("d", { kind: "export" }))).toBe("/overview");
  });

  it("rounds progress and keeps unmeasured work unmeasured", () => {
    expect(progressPercent(job("a", { progress: 0.624 }))).toBe(62);
    expect(progressPercent(job("b", { progress: 1.2 }))).toBe(100);
    expect(progressPercent(job("c"))).toBeNull();
  });

  it("reports how the jobs seen in the mini window ended", () => {
    const jobs = [
      job("ok", { status: "succeeded" }),
      job("bad", { status: "failed" }),
      job("cut", { status: "interrupted" }),
      job("other", { status: "succeeded" }),
      job("stopped", { status: "cancelled" }),
    ];
    const o = outcome(jobs, new Set(["ok", "bad", "cut", "stopped"]));
    expect(o.succeeded.map((j) => j.id)).toEqual(["ok"]);
    expect(o.failed.map((j) => j.id)).toEqual(["bad", "cut"]);
  });
});
