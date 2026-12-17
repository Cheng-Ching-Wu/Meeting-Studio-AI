import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { toast } from "vue-sonner";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { isActive, jobLabel, needsAttention } from "@/lib/jobs";
import { useModelsStore } from "@/stores/models";
import type { JobEvent, JobView } from "@/types/backend";

/** Background jobs, kept current by `jobs://event`. */
export const useJobsStore = defineStore("jobs", () => {
  const jobs = ref<JobView[]>([]);
  let listening = false;

  async function refresh() {
    if (!inTauri()) return;
    try {
      jobs.value = await ipc.jobsList();
    } catch {
      /* keep the last list */
    }
  }

  function upsert(job: JobView) {
    const i = jobs.value.findIndex((j) => j.id === job.id);
    const previous = i >= 0 ? jobs.value[i] : undefined;
    if (i >= 0) jobs.value.splice(i, 1, job);
    else jobs.value.unshift(job);
    // Tell the user when something finishes while they look elsewhere.
    if (previous && previous.status !== job.status) {
      const what = `${jobLabel(job)}${titleSuffix(job)}`;
      if (job.status === "succeeded") toast.success(`${what}完成`);
      else if (job.status === "failed") toast.error(`${what}失敗`, { description: job.errorMessage ?? undefined });
    }
  }

  async function start() {
    if (!inTauri() || listening) return;
    listening = true;
    await listen<JobEvent>("jobs://event", ({ payload }) => upsert(payload.job));
    await refresh();
  }

  async function act(action: () => Promise<void>, failure: string) {
    try {
      await action();
    } catch (e) {
      toast.error(e instanceof IpcError ? e.message : failure);
    }
    await refresh();
  }

  const cancel = (j: JobView) => act(() => ipc.jobCancel(j.id), "取消失敗");
  const retry = (j: JobView) => act(() => ipc.jobRetry(j.id), "重試失敗");
  const dismiss = (j: JobView) => act(() => ipc.jobDismiss(j.id), "移除失敗");
  const dismissFinished = () => act(async () => void (await ipc.jobsDismissFinished()), "清除失敗");

  const active = computed(() => jobs.value.filter(isActive));
  const attention = computed(() => jobs.value.filter(needsAttention));

  /** "：Whisper Large-v3" for model jobs, "：週會" for meeting jobs. */
  function titleSuffix(j: JobView): string {
    if (j.meetingTitle) return `：${j.meetingTitle}`;
    if (j.modelId) {
      const m = useModelsStore().models.find((x) => x.id === j.modelId);
      return `：${m?.name ?? j.modelId}`;
    }
    return "";
  }

  return { jobs, active, attention, start, refresh, upsert, cancel, retry, dismiss, dismissFinished, titleSuffix };
});
