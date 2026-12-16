// Cloud transcription (docs/CLOUD_DEFAULT_PLAN.md): whether new
// transcriptions run in the cloud, which providers have a key, and what an
// upload is estimated to cost. The keys themselves stay in the backend
// (Windows Credential Manager).
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { inTauri, ipc } from "@/lib/ipc";
import type { CloudAsrCompat, CloudAsrProvider, CloudAsrStatus } from "@/types/backend";

/** Estimated cost of `durationMs` of audio, in US dollars; null when the price is unknown. */
export function estimateUsd(
  provider: CloudAsrProvider, durationMs: number, keyterms: boolean, language?: string,
): number | null {
  const p = provider.price;
  if (!p.known) return null;
  const base = language === "zh-en" ? (p.multilingualPerHour ?? p.perHour) : p.perHour;
  const perHour = base + p.diarizationPerHour + (keyterms ? p.keytermsPerHour : 0);
  return (perHour * durationMs) / 3_600_000;
}

export function formatUsd(usd: number): string {
  return usd < 0.01 ? "不到 $0.01" : `$${usd.toFixed(2)}`;
}

export const useCloudAsrStore = defineStore("cloudAsr", () => {
  const status = ref<CloudAsrStatus | null>(null);

  const provider = computed(() => status.value?.providers.find((p) => p.id === status.value?.provider) ?? null);
  /** New transcriptions go to the cloud (the global setting). */
  const cloudMode = computed(() => !!status.value?.cloud);
  /** The selected provider has a key: cloud transcription can run. */
  const configured = computed(() => !!provider.value?.hasKey);
  /** Cloud mode is on and its provider has a key: transcription needs no local model. */
  const ready = computed(() => cloudMode.value && configured.value);

  async function refresh() {
    if (!inTauri()) return;
    status.value = await ipc.cloudAsrStatus();
  }

  async function setCloud(on: boolean) {
    await ipc.settingsSet("processing.mode", on ? "cloud" : "local");
    await refresh();
  }

  async function setProvider(providerId: string) {
    await ipc.settingsSet("cloud_asr.provider", providerId);
    await refresh();
  }

  async function setCompat(config: CloudAsrCompat) {
    await ipc.cloudAsrSetCompat(config);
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

  async function setConfirm(mode: "first" | "always") {
    await ipc.settingsSet("cloud_asr.confirm", mode);
    await refresh();
  }

  /** Whether starting an upload needs the confirmation dialog. */
  const needsConfirm = computed(() => !status.value?.confirmed || status.value?.confirm === "always");

  async function markConfirmed() {
    if (status.value?.confirmed) return;
    await ipc.settingsSet("cloud_asr.confirmed", true);
    await refresh();
  }

  /** Auto-transcribe in cloud mode uploads only with this consent; without it recordings wait. */
  const autoUpload = computed(() => cloudMode.value && !!status.value?.autoTranscribe && !!status.value?.autoConsent);
  const autoWaiting = computed(() => cloudMode.value && !!status.value?.autoTranscribe && !status.value?.autoConsent);

  async function giveAutoConsent() {
    await ipc.settingsSet("cloud_asr.auto_consent", true);
    await refresh();
  }

  /** Estimated cost with the selected provider, or null before the status is known or without a price. */
  function estimate(durationMs: number, language?: string): number | null {
    const p = provider.value;
    return p && status.value ? estimateUsd(p, durationMs, status.value.keyterms, language) : null;
  }

  return {
    status, provider, cloudMode, configured, ready, needsConfirm, autoUpload, autoWaiting,
    refresh, setCloud, setProvider, setCompat, setKey, deleteKey, setConfirm, markConfirmed, giveAutoConsent, estimate,
  };
});
