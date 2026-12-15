import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { useIntervalFn } from "@vueuse/core";
import { listen } from "@tauri-apps/api/event";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { computeVerdict, probeMatchesHardware } from "@/lib/engine";
import type { EngineSetupState, EngineState, FfmpegStatus, HardwareReport, OllamaStatus, ProbeReport, ResourceUsage } from "@/types/backend";

/** Hardware, live resource usage and engine availability. All values are measured. */
export const useSystemStore = defineStore("system", () => {
  const hardware = ref<HardwareReport | null>(null);
  const hardwareError = ref<string | null>(null);
  const detecting = ref(false);

  const usage = ref<ResourceUsage | null>(null);
  const ollama = ref<OllamaStatus | null>(null);
  const ffmpeg = ref<FfmpegStatus | null>(null);

  const engine = ref<EngineState | null>(null);
  const probe = ref<ProbeReport | null>(null);
  const probing = ref(false);
  const probeError = ref<string | null>(null);
  const restartingEngine = ref(false);
  const engineSetup = ref<EngineSetupState | null>(null);

  async function detectHardware() {
    if (!inTauri()) {
      hardwareError.value = "需在桌面應用程式中執行才能偵測硬體";
      return;
    }
    detecting.value = true;
    hardwareError.value = null;
    try {
      hardware.value = await ipc.hardwareDetect();
    } catch (e) {
      hardwareError.value = e instanceof IpcError ? e.message : "硬體偵測失敗";
    } finally {
      detecting.value = false;
    }
  }

  async function refreshUsage() {
    if (!inTauri()) return;
    try {
      usage.value = await ipc.hardwareUsage();
    } catch {
      /* transient; keep the last value */
    }
  }

  async function refreshOllama() {
    if (!inTauri()) return;
    try {
      ollama.value = await ipc.ollamaStatus();
    } catch (e) {
      ollama.value = { state: "notRunning", message: e instanceof IpcError ? e.message : "無法查詢 Ollama 狀態" };
    }
  }

  async function refreshFfmpeg() {
    if (!inTauri()) return;
    try {
      ffmpeg.value = await ipc.ffmpegStatus();
    } catch (e) {
      ffmpeg.value = { state: "notFound", message: e instanceof IpcError ? e.message : "無法檢查 FFmpeg" };
    }
  }

  async function refreshEngine() {
    if (!inTauri()) return;
    try {
      const status = await ipc.engineStatus();
      engine.value = status.engine;
      probe.value = status.probe;
    } catch (e) {
      engine.value = { state: "failed", message: e instanceof IpcError ? e.message : "無法查詢 AI 引擎狀態" };
    }
  }

  async function restartEngine() {
    restartingEngine.value = true;
    try {
      await ipc.engineRestart();
    } catch {
      /* the state event carries the failure message */
    } finally {
      restartingEngine.value = false;
      await refreshEngine();
    }
  }

  async function refreshEngineSetup() {
    if (!inTauri()) return;
    try {
      engineSetup.value = await ipc.engineSetupStatus();
    } catch {
      engineSetup.value = null;
    }
  }

  /** Install the engine runtime; progress arrives as `engine://setup` events. */
  async function startEngineSetup() {
    try {
      await ipc.engineSetupStart();
    } catch (e) {
      engineSetup.value = {
        state: "failed",
        code: e instanceof IpcError ? e.code : "INTERNAL",
        message: e instanceof IpcError ? e.message : "無法開始安裝 AI 引擎",
      };
    }
  }

  async function cancelEngineSetup() {
    await ipc.engineSetupCancel().catch(() => undefined);
  }

  /** Real inference test on every device (takes a few seconds). */
  async function runProbe() {
    probing.value = true;
    probeError.value = null;
    try {
      probe.value = await ipc.engineProbe();
    } catch (e) {
      probeError.value = e instanceof IpcError ? e.message : "相容性測試失敗";
    } finally {
      probing.value = false;
    }
  }

  // Status bar polling. Cheap calls only; full detection is on demand.
  const usagePoll = useIntervalFn(refreshUsage, 5000, { immediate: false });
  const ollamaPoll = useIntervalFn(refreshOllama, 15000, { immediate: false });

  async function start() {
    if (inTauri()) {
      // Pushed by the backend on every engine state change.
      await listen<EngineState>("engine://state", (e) => {
        engine.value = e.payload;
      });
      await listen<EngineSetupState>("engine://setup", (e) => {
        engineSetup.value = e.payload;
      });
    }
    await Promise.all([detectHardware(), refreshUsage(), refreshOllama(), refreshEngine(), refreshEngineSetup(), refreshFfmpeg()]);
    usagePoll.resume();
    ollamaPoll.resume();
  }

  /** First NVIDIA device seen by NVML, if any. Inference support is not implied. */
  const primaryNvidia = computed(() => hardware.value?.nvidia?.devices[0] ?? null);

  /** A probe saved in an earlier session no longer counts once the GPUs changed. */
  const probeStale = computed(() => !!probe.value && !probeMatchesHardware(probe.value, hardware.value));
  const verdict = computed(() => computeVerdict(probeStale.value ? null : probe.value));

  return {
    hardware,
    hardwareError,
    detecting,
    usage,
    ollama,
    ffmpeg,
    primaryNvidia,
    engine,
    probe,
    probing,
    probeError,
    restartingEngine,
    engineSetup,
    probeStale,
    verdict,
    detectHardware,
    refreshOllama,
    refreshFfmpeg,
    refreshEngine,
    restartEngine,
    refreshEngineSetup,
    startEngineSetup,
    cancelEngineSetup,
    runProbe,
    start,
  };
});
