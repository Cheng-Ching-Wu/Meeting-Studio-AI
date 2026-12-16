// First-run setup: the steps, and which features work with what is set up
// right now. Every step can be skipped, so each one says what the user
// would go without. The cloud route (docs/CLOUD_DEFAULT_PLAN.md 4.2) never
// shows the engine, model, Ollama or Hugging Face steps.

import type { ComputeVerdict } from "@/lib/engine";
import type { ModelKind, ModelView } from "@/types/backend";

/** localStorage key: the step to reopen after a restart started from setup. */
export const RESUME_KEY = "onboarding.resume";

export type Mode = "cloud" | "local";

export type StepId =
  | "welcome" | "mode" | "cloud" | "summary"
  | "hardware" | "storage" | "engine" | "ffmpeg" | "ollama" | "token" | "models" | "test";

export interface Step {
  id: StepId;
  title: string;
}

const LOCAL_STEPS: Step[] = [
  { id: "hardware", title: "硬體偵測" },
  // Before the engine and the models: they are the bulk of the data.
  { id: "storage", title: "資料位置" },
  { id: "engine", title: "AI 引擎" },
  { id: "ffmpeg", title: "FFmpeg" },
  { id: "ollama", title: "Ollama" },
  { id: "token", title: "Hugging Face Token" },
  { id: "models", title: "模型下載" },
];

/** The steps of the route `mode` takes. */
export function stepsFor(mode: Mode): Step[] {
  const head: Step[] = [{ id: "welcome", title: "歡迎" }, { id: "mode", title: "處理方式" }];
  const route: Step[] = mode === "cloud"
    ? [{ id: "cloud", title: "語音辨識服務" }, { id: "summary", title: "摘要方式" }]
    : LOCAL_STEPS;
  return [...head, ...route, { id: "test", title: mode === "cloud" ? "完成" : "環境測試" }];
}

/** Every step of both routes, for lookups by id (a resumed step). */
export const ALL_STEPS: Step[] = [...stepsFor("cloud"), ...LOCAL_STEPS];

export interface SetupState {
  mode: Mode;
  /** The cloud transcription provider has a key. */
  cloudKey: boolean;
  /** A cloud summary model is set up, or a ChatGPT plan is signed in. */
  cloudSummary: boolean;
  engineReady: boolean;
  verdict: ComputeVerdict["kind"];
  ffmpegReady: boolean;
  ollamaRunning: boolean;
  tokenConfigured: boolean;
  models: ModelView[];
}

export interface Missing {
  /** The step where this can be fixed. */
  step: StepId;
  text: string;
}

export interface Feature {
  id: "transcribe" | "diarize" | "align" | "summary";
  label: string;
  missing: Missing[];
}

export function modelReady(m: ModelView): boolean {
  return m.status === "ready" || m.status === "bundled";
}

function hasReady(models: ModelView[], kind: ModelKind): boolean {
  return models.some((m) => m.kind === kind && modelReady(m));
}

/** Each feature and what it still needs. An empty `missing` means it works. */
export function features(s: SetupState): Feature[] {
  return s.mode === "cloud" ? cloudFeatures(s) : localFeatures(s);
}

function cloudFeatures(s: SetupState): Feature[] {
  const key: Missing[] = s.cloudKey ? [] : [{ step: "cloud", text: "尚未設定語音辨識服務的 API 金鑰" }];
  const transcribe: Missing[] = [...key];
  if (!s.ffmpegReady) transcribe.push({ step: "ffmpeg", text: "找不到 FFmpeg，無法讀取音訊檔" });
  const localSummary = s.ollamaRunning && hasReady(s.models, "summary");
  const summary: Missing[] = s.cloudSummary || localSummary
    ? []
    : [{ step: "summary", text: "尚未設定雲端摘要模型或 ChatGPT 方案" }];
  return [
    { id: "transcribe", label: "匯入音訊與轉錄", missing: transcribe },
    { id: "diarize", label: "講者分離", missing: [...key] },
    { id: "align", label: "字詞時間對齊", missing: [...key] },
    { id: "summary", label: "AI 摘要", missing: summary },
  ];
}

function localFeatures(s: SetupState): Feature[] {
  const engine: Missing[] = s.engineReady ? [] : [{ step: "engine", text: "AI 引擎尚未就緒" }];

  const transcribe: Missing[] = [...engine];
  if (!s.ffmpegReady) transcribe.push({ step: "ffmpeg", text: "找不到 FFmpeg，無法讀取音訊檔" });
  if (!hasReady(s.models, "asr")) transcribe.push({ step: "models", text: "尚未下載語音辨識模型" });

  const diarize: Missing[] = [...engine];
  if (!hasReady(s.models, "diarization")) {
    // The token is only needed to download the model, not to run it.
    if (!s.tokenConfigured) diarize.push({ step: "token", text: "需要 Hugging Face Token 才能下載講者分離模型" });
    diarize.push({ step: "models", text: "尚未下載講者分離模型" });
  }

  const align: Missing[] = [...engine];
  if (!hasReady(s.models, "alignment")) align.push({ step: "models", text: "尚未下載字詞對齊模型" });

  // A cloud summary model or ChatGPT plan also summarizes in local mode.
  const summary: Missing[] = [];
  if (!s.cloudSummary) {
    if (!s.ollamaRunning) summary.push({ step: "ollama", text: "Ollama 沒有在執行" });
    if (!hasReady(s.models, "summary")) summary.push({ step: "models", text: "尚未下載摘要模型" });
  }

  return [
    { id: "transcribe", label: "匯入音訊與轉錄", missing: transcribe },
    { id: "diarize", label: "講者分離", missing: diarize },
    { id: "align", label: "字詞時間對齊", missing: align },
    { id: "summary", label: "AI 摘要", missing: summary },
  ];
}

/** Features that do not work now because of something fixed in this step. */
export function unavailableAt(step: StepId, all: Feature[]): { label: string; reasons: string[] }[] {
  return all
    .map((f) => ({ label: f.label, reasons: f.missing.filter((m) => m.step === step).map((m) => m.text) }))
    .filter((f) => f.reasons.length > 0);
}

/** Said once, wherever speed matters: CPU works, only slower. */
export function computeNote(verdict: ComputeVerdict["kind"]): string | null {
  if (verdict === "cpu") return "沒有通過測試的 GPU，AI 會在 CPU 上執行，速度較慢。";
  if (verdict === "none") return "尚未執行相容性測試，還不知道這台電腦能否使用 GPU。";
  return null;
}
