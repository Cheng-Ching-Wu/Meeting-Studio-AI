// Typed wrappers around Tauri commands. The frontend never talks to the AI
// engine or the file system directly: everything goes through these.

import { invoke } from "@tauri-apps/api/core";
import type {
  AppError,
  AppInfo,
  EngineInfo,
  EngineStatus,
  HardwareReport,
  OllamaStatus,
  OverviewStats,
  ProbeReport,
  ResourceUsage,
} from "@/types/backend";

export class IpcError extends Error {
  constructor(
    public readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "IpcError";
  }
}

function isAppError(e: unknown): e is AppError {
  return typeof e === "object" && e !== null && "code" in e && "message" in e;
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    if (isAppError(e)) throw new IpcError(e.code, e.message);
    throw new IpcError("IPC_FAILED", typeof e === "string" ? e : "與應用程式核心的連線失敗");
  }
}

/** True when running inside the Tauri shell (false in a plain browser / unit tests). */
export function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export const ipc = {
  appInfo: () => call<AppInfo>("app_info"),
  hardwareDetect: () => call<HardwareReport>("hardware_detect"),
  hardwareUsage: () => call<ResourceUsage>("hardware_usage"),
  settingsGetAll: () => call<Record<string, unknown>>("settings_get_all"),
  settingsSet: (key: string, value: unknown) => call<void>("settings_set", { key, value }),
  ollamaStatus: () => call<OllamaStatus>("ollama_status"),
  overviewStats: () => call<OverviewStats>("overview_stats"),
  engineStatus: () => call<EngineStatus>("engine_status"),
  engineRestart: () => call<EngineInfo>("engine_restart"),
  engineProbe: () => call<ProbeReport>("engine_probe"),
};
