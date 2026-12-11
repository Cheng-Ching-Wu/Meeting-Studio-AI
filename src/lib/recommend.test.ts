import { describe, expect, it } from "vitest";
import { recommend, VRAM_HEADROOM } from "./recommend";
import type { ComputeVerdict } from "./engine";
import type { ModelView } from "@/types/backend";

const GB = 1e9;

function model(id: string, kind: ModelView["kind"], vram: number, language: string | null = null): ModelView {
  return {
    id, kind, name: id, description: "", provider: "huggingface", source: id, license: "", gated: false, language,
    requirements: { vramBytes: vram, ramBytes: 2 * GB, measured: true }, pageUrl: null, status: "notDownloaded",
    sizeBytes: null, downloadedBytes: null, revision: null, path: null, isDefault: false, loadTest: null, lastError: null,
  };
}

const models = [
  model("asr-large-v3", "asr", 3.3 * GB),
  model("asr-large-v3-turbo", "asr", 1.8 * GB),
  model("asr-small", "asr", 0.8 * GB),
  model("diarization-community-1", "diarization", 2.2 * GB),
  model("align-zh", "alignment", 1.7 * GB, "zh"),
  model("summary-qwen3-4b", "summary", 4 * GB),
  model("summary-qwen3-8b", "summary", 6.5 * GB),
];

const gpu = { kind: "gpu", device: {} } as unknown as ComputeVerdict;
const cpu: ComputeVerdict = { kind: "cpu", reason: "noCuda" };

describe("recommend", () => {
  it("uses the best models when VRAM allows", () => {
    const r = recommend(models, { verdict: gpu, freeVram: 12 * GB, freeRam: 8 * GB });
    expect(r.get("asr")).toMatchObject({ id: "asr-large-v3", device: "cuda" });
    expect(r.get("summary")).toMatchObject({ id: "summary-qwen3-8b" });
    expect(r.get("alignment:zh")).toMatchObject({ device: "cuda" });
  });

  it("matches the 6 GB laptop measured in Phase 0 (about 4.6 GB free)", () => {
    const r = recommend(models, { verdict: gpu, freeVram: 4.6 * GB, freeRam: 3 * GB });
    expect(r.get("asr")).toMatchObject({ id: "asr-large-v3", device: "cuda" });
    expect(r.get("summary")).toMatchObject({ id: "summary-qwen3-4b" });
  });

  it("steps down by free memory, not by card size", () => {
    const r = recommend(models, { verdict: gpu, freeVram: 1.8 * GB + VRAM_HEADROOM, freeRam: 8 * GB });
    expect(r.get("asr")).toMatchObject({ id: "asr-large-v3-turbo", device: "cuda" });
    expect(r.get("diarization")).toMatchObject({ device: "cpu" });
  });

  it("falls back to CPU without a verified GPU, and to the small model when RAM is short", () => {
    expect(recommend(models, { verdict: cpu, freeVram: null, freeRam: 8 * GB }).get("asr")).toMatchObject({
      id: "asr-large-v3-turbo",
      device: "cpu",
    });
    expect(recommend(models, { verdict: cpu, freeVram: null, freeRam: 1 * GB }).get("asr")).toMatchObject({
      id: "asr-small",
      device: "cpu",
    });
  });

  it("ignores free VRAM when the GPU did not pass the probe", () => {
    const r = recommend(models, { verdict: { kind: "cpu", reason: "gpuFailed" }, freeVram: 24 * GB, freeRam: 8 * GB });
    expect(r.get("asr")?.device).toBe("cpu");
    expect(r.get("summary")?.id).toBe("summary-qwen3-4b");
  });

  it("recommends nothing before the machine has been probed", () => {
    expect(recommend(models, { verdict: { kind: "none" }, freeVram: 24 * GB, freeRam: 8 * GB }).size).toBe(0);
  });
});
