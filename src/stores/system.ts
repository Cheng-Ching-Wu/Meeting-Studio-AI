import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { useIntervalFn } from "@vueuse/core";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import type { HardwareReport, OllamaStatus, ResourceUsage } from "@/types/backend";

/** Hardware, live resource usage and engine availability. All values are measured. */
export const useSystemStore = defineStore("system", () => {
  const hardware = ref<HardwareReport | null>(null);
  const hardwareError = ref<string | null>(null);
  const detecting = ref(false);

  const usage = ref<ResourceUsage | null>(null);
  const ollama = ref<OllamaStatus | null>(null);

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

  // Status bar polling. Cheap calls only; full detection is on demand.
  const usagePoll = useIntervalFn(refreshUsage, 5000, { immediate: false });
  const ollamaPoll = useIntervalFn(refreshOllama, 15000, { immediate: false });

  async function start() {
    await Promise.all([detectHardware(), refreshUsage(), refreshOllama()]);
    usagePoll.resume();
    ollamaPoll.resume();
  }

  /** First NVIDIA device seen by NVML, if any. Inference support is not implied. */
  const primaryNvidia = computed(() => hardware.value?.nvidia?.devices[0] ?? null);

  return {
    hardware,
    hardwareError,
    detecting,
    usage,
    ollama,
    primaryNvidia,
    detectHardware,
    refreshOllama,
    start,
  };
});
