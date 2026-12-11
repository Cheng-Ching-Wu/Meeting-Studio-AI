import { describe, expect, it } from "vitest";
import { features, unavailableAt, type SetupState } from "./onboarding";
import type { ModelView } from "@/types/backend";

function model(kind: ModelView["kind"], status: ModelView["status"]): ModelView {
  return { kind, status } as ModelView;
}

const everything: SetupState = {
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
});
