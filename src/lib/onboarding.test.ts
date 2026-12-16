import { describe, expect, it } from "vitest";
import { features, stepsFor, unavailableAt, type SetupState } from "./onboarding";
import type { ModelView } from "@/types/backend";

function model(kind: ModelView["kind"], status: ModelView["status"]): ModelView {
  return { kind, status } as ModelView;
}

const everything: SetupState = {
  mode: "local",
  cloudKey: false,
  cloudSummary: false,
  engineReady: true,
  verdict: "gpu",
  ffmpegReady: true,
  ollamaRunning: true,
  tokenConfigured: true,
  models: [model("asr", "ready"), model("diarization", "ready"), model("alignment", "ready"), model("summary", "ready")],
};

describe("onboarding features", () => {
  it("has nothing missing when everything is set up", () => {
    expect(features(everything).every((f) => f.missing.length === 0)).toBe(true);
  });

  it("points each gap to the step that fixes it", () => {
    const all = features({ ...everything, ffmpegReady: false, ollamaRunning: false });
    expect(unavailableAt("ffmpeg", all).map((f) => f.label)).toEqual(["匯入音訊與轉錄"]);
    expect(unavailableAt("ollama", all).map((f) => f.label)).toEqual(["AI 摘要"]);
    expect(unavailableAt("token", all)).toEqual([]);
  });

  it("counts a cloud summary model as AI summary in local mode", () => {
    const all = features({ ...everything, ollamaRunning: false, models: [], cloudSummary: true });
    expect(all.find((f) => f.id === "summary")?.missing).toEqual([]);
  });

  it("only asks for the token while the diarization model is missing", () => {
    const noToken = { ...everything, tokenConfigured: false };
    expect(unavailableAt("token", features(noToken))).toEqual([]);
    const notDownloaded = { ...noToken, models: everything.models.filter((m) => m.kind !== "diarization") };
    expect(unavailableAt("token", features(notDownloaded)).map((f) => f.label)).toEqual(["講者分離"]);
  });

  it("does not count a download in progress as ready", () => {
    const s = { ...everything, models: [model("asr", "downloading")] };
    expect(features(s).find((f) => f.id === "transcribe")?.missing.map((m) => m.step)).toEqual(["models"]);
  });

  it("needs only a key and FFmpeg in cloud mode", () => {
    const fresh: SetupState = {
      mode: "cloud", cloudKey: false, cloudSummary: false, engineReady: false, verdict: "none",
      ffmpegReady: true, ollamaRunning: false, tokenConfigured: false, models: [],
    };
    const all = features(fresh);
    expect(unavailableAt("cloud", all).map((f) => f.label)).toEqual(["匯入音訊與轉錄", "講者分離", "字詞時間對齊"]);
    expect(unavailableAt("summary", all).map((f) => f.label)).toEqual(["AI 摘要"]);
    expect(unavailableAt("engine", all)).toEqual([]);
    const ready = features({ ...fresh, cloudKey: true, cloudSummary: true });
    expect(ready.every((f) => f.missing.length === 0)).toBe(true);
  });

  it("keeps the engine and model steps off the cloud route", () => {
    const cloud = stepsFor("cloud").map((s) => s.id);
    expect(cloud).toEqual(["welcome", "mode", "cloud", "summary", "test"]);
    expect(stepsFor("local").map((s) => s.id)).toContain("engine");
  });
});
