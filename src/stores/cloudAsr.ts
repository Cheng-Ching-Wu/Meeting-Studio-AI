// Cloud transcription (docs/CLOUD_DEFAULT_PLAN.md): whether new
// transcriptions run in the cloud, and which providers have a key. The keys
// themselves stay in the backend (Windows Credential Manager).
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { inTauri, ipc } from "@/lib/ipc";
import type { CloudAsrStatus } from "@/types/backend";

export const useCloudAsrStore = defineStore("cloudAsr", () => {
  const status = ref<CloudAsrStatus | null>(null);

  const provider = computed(() => status.value?.providers.find((p) => p.id === status.value?.provider) ?? null);
  /** Cloud mode is on and its provider has a key: transcription needs no local model. */
  const ready = computed(() => !!status.value?.cloud && !!provider.value?.hasKey);

  async function refresh() {
    if (!inTauri()) return;
    status.value = await ipc.cloudAsrStatus();
  }

  async function setCloud(on: boolean) {
    await ipc.settingsSet("processing.mode", on ? "cloud" : "local");
    await refresh();
  }

  async function setKey(providerId: string, key: string) {
    await ipc.cloudAsrSetKey(providerId, key);
    await refresh();
  }

  async function deleteKey(providerId: string) {
    await ipc.cloudAsrDeleteKey(providerId);
    await refresh();
  }

  return { status, provider, ready, refresh, setCloud, setKey, deleteKey };
});
