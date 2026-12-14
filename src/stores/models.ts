import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { useDebounceFn } from "@vueuse/core";
import { toast } from "vue-sonner";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { recommend } from "@/lib/recommend";
import { useSystemStore } from "@/stores/system";
import type { ModelEvent, ModelView } from "@/types/backend";

export interface DownloadProgress {
  downloadedBytes: number;
  totalBytes: number;
  bytesPerSec: number;
}

function message(e: unknown, fallback: string): string {
  return e instanceof IpcError ? e.message : fallback;
}

/** Installed models, downloads in progress, and the Hugging Face token state. */
export const useModelsStore = defineStore("models", () => {
  const system = useSystemStore();

  const models = ref<ModelView[]>([]);
  const loading = ref(false);
  const loadError = ref<string | null>(null);
  const progress = ref<Record<string, DownloadProgress>>({});
  /** Per-model action in flight (verifying, testing, deleting). */
  const busy = ref<Record<string, string>>({});
  const tokenConfigured = ref<boolean | null>(null);
  let listening = false;

  async function refresh() {
    if (!inTauri()) return;
    loading.value = true;
    try {
      models.value = await ipc.modelsList();
      loadError.value = null;
    } catch (e) {
      loadError.value = message(e, "無法讀取模型清單");
    } finally {
      loading.value = false;
    }
  }
  const refreshSoon = useDebounceFn(refresh, 150);

  async function start() {
    if (!inTauri()) return;
    if (!listening) {
      listening = true;
      await listen<ModelEvent>("models://event", ({ payload }) => {
        if (payload.type === "progress") {
          const { id, ...p } = payload;
          progress.value = { ...progress.value, [id]: p };
        } else {
          const { [payload.id]: _done, ...rest } = progress.value;
          progress.value = rest;
          refreshSoon();
        }
      });
    }
    await Promise.all([refresh(), refreshToken()]);
  }

  async function refreshToken() {
    try {
      tokenConfigured.value = (await ipc.hfTokenStatus()).configured;
    } catch {
      tokenConfigured.value = null;
    }
  }

  async function run(id: string, label: string, action: () => Promise<unknown>, success?: string) {
    busy.value = { ...busy.value, [id]: label };
    try {
      await action();
      if (success) toast.success(success);
    } catch (e) {
      toast.error(message(e, `${label}失敗`));
    } finally {
      const { [id]: _done, ...rest } = busy.value;
      busy.value = rest;
      await refresh();
    }
  }

  const download = (m: ModelView) => run(m.id, "加入下載佇列", () => ipc.modelDownload(m.id));
  const cancel = (m: ModelView) => run(m.id, "暫停", () => ipc.modelCancel(m.id));
  const remove = (m: ModelView) => run(m.id, "刪除", () => ipc.modelDelete(m.id), `已刪除 ${m.name}`);
  const verify = (m: ModelView) => run(m.id, "校驗", () => ipc.modelVerify(m.id), `${m.name} 檔案完整`);
  const setDefault = (m: ModelView) => run(m.id, "設定預設", () => ipc.modelSetDefault(m.id));
  const loadTest = (m: ModelView, device: "cuda" | "cpu") =>
    run(m.id, "載入測試", () => ipc.modelLoadTest(m.id, device), `${m.name} 載入測試通過`);

  /** Returns the Hugging Face account name on success. */
  async function saveToken(token: string): Promise<string> {
    const name = await ipc.hfTokenSet(token);
    tokenConfigured.value = true;
    return name;
  }

  async function deleteToken() {
    await ipc.hfTokenDelete();
    tokenConfigured.value = false;
  }

  /** Measured free memory right now on the verified GPU. */
  const freeVram = computed(() => {
    const v = system.verdict;
    if (v.kind !== "gpu") return null;
    const live = system.usage?.gpuMemory.find((g) => g.index === v.device.index);
    return live ? live.total - live.used : v.device.freeMemory;
  });

  const recommendations = computed(() =>
    recommend(models.value, {
      verdict: system.verdict,
      freeVram: freeVram.value,
      freeRam: system.usage?.memory?.availableBytes ?? null,
    }),
  );

  const summaryModels = computed(() => models.value.filter((model) =>
    model.kind === "summary" && model.provider === "ollama" && model.status === "ready",
  ));
  const defaultSummaryId = computed(() =>
    (summaryModels.value.find((model) => model.isDefault) ?? summaryModels.value[0])?.id ?? "",
  );

  return {
    models,
    loading,
    loadError,
    progress,
    busy,
    tokenConfigured,
    freeVram,
    recommendations,
    summaryModels,
    defaultSummaryId,
    start,
    refresh,
    download,
    cancel,
    remove,
    verify,
    setDefault,
    loadTest,
    saveToken,
    deleteToken,
  };
});
