<script setup lang="ts">
// Moving the data folder. The copy runs as a background job; the switch to
// the new folder happens at the next start, and the old copy stays until
// the user deletes it here.
import { computed, onMounted, ref, watch } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { toast } from "vue-sonner";
import { AlertTriangle, FolderInput, Loader2, RotateCw, Trash2 } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Progress } from "@/components/ui/progress";
import { formatBytes } from "@/lib/format";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { isActive } from "@/lib/jobs";
import { RESUME_KEY } from "@/lib/onboarding";
import { useJobsStore } from "@/stores/jobs";
import type { LocationState, MovePreview } from "@/types/backend";

const props = defineProps<{
  /** Onboarding step to come back to after the restart. */
  resumeStep?: string;
}>();
const emit = defineEmits<{ changed: [] }>();

const jobs = useJobsStore();
const state = ref<LocationState | null>(null);
const jobId = ref<string | null>(null);
// A copy started earlier (another page, before this card was shown) counts too.
const job = computed(
  () => (jobId.value ? jobs.jobs.find((j) => j.id === jobId.value) : jobs.jobs.find((j) => j.isRelocate && isActive(j))) ?? null,
);
const running = computed(() => !!job.value && isActive(job.value));

const candidate = ref<MovePreview | null>(null);
const busy = ref(false);
const confirmDelete = ref(false);

function message(e: unknown, fallback: string) {
  return e instanceof IpcError ? e.message : fallback;
}

async function refresh() {
  if (!inTauri()) return;
  state.value = await ipc.locationState().catch(() => null);
}
onMounted(refresh);

watch(
  () => job.value?.status,
  (status) => {
    if (!status || isActive(job.value!)) return;
    if (status === "succeeded") toast.success("資料已複製到新位置", { description: "重新啟動應用程式後就會改用新位置。" });
    else if (status === "failed") toast.error("搬移沒有完成", { description: job.value?.errorMessage ?? undefined });
    void refresh();
  },
);

async function pick() {
  const path = await open({ directory: true, multiple: false, title: "選擇新的資料位置（空的資料夾）" });
  if (typeof path !== "string") return;
  busy.value = true;
  try {
    candidate.value = await ipc.locationCheck(path);
  } catch (e) {
    // A folder with other files in it: offer a new folder inside it.
    if (e instanceof IpcError && e.code === "TARGET_NOT_EMPTY") {
      try {
        candidate.value = await ipc.locationCheck(`${path.replace(/[\\/]+$/, "")}\\Meeting Studio`);
      } catch (e2) {
        toast.error(message(e2, "無法使用這個位置"));
      }
    } else {
      toast.error(message(e, "無法使用這個位置"));
    }
  } finally {
    busy.value = false;
  }
}

async function start() {
  const c = candidate.value;
  if (!c || busy.value) return;
  busy.value = true;
  try {
    const j = await ipc.locationMoveStart(c.target);
    jobs.upsert(j);
    jobId.value = j.id;
    candidate.value = null;
  } catch (e) {
    toast.error(message(e, "無法開始搬移"));
  } finally {
    busy.value = false;
  }
}

async function restart() {
  busy.value = true;
  if (props.resumeStep) localStorage.setItem(RESUME_KEY, props.resumeStep);
  try {
    await ipc.appRestart();
  } catch (e) {
    localStorage.removeItem(RESUME_KEY);
    busy.value = false;
    toast.error(message(e, "無法重新啟動"));
  }
}

async function cancelMove() {
  busy.value = true;
  try {
    await ipc.locationMoveCancel();
    toast.success("已取消搬移，複製到新位置的檔案已刪除");
  } catch (e) {
    toast.error(message(e, "無法取消搬移"));
  } finally {
    busy.value = false;
  }
  await refresh();
}

async function deletePrevious() {
  busy.value = true;
  try {
    await ipc.locationDeletePrevious();
    toast.success("已刪除舊位置的資料");
    confirmDelete.value = false;
    emit("changed");
  } catch (e) {
    toast.error(message(e, "無法刪除舊位置的資料"));
  } finally {
    busy.value = false;
  }
  await refresh();
}
</script>

<template>
  <div class="flex flex-col gap-3 text-sm">
    <div v-if="state?.pendingTarget" role="status" class="flex flex-wrap items-center gap-2 rounded-md border border-warning/50 bg-warning/10 p-3">
      <AlertTriangle class="size-4 shrink-0 text-warning" aria-hidden="true" />
      <span class="min-w-0 flex-1">
        資料已複製到 <span class="font-mono text-xs break-all">{{ state.pendingTarget }}</span>，重新啟動後改用新位置。
      </span>
      <Button size="sm" :disabled="busy" @click="restart">
        <Loader2 v-if="busy" class="size-4 animate-spin" aria-hidden="true" /><RotateCw v-else class="size-4" aria-hidden="true" />立即重新啟動
      </Button>
      <Button size="sm" variant="ghost" :disabled="busy" @click="cancelMove">取消搬移</Button>
    </div>

    <div v-if="state?.previous" class="flex flex-wrap items-center gap-2 rounded-md border border-border p-3">
      <span class="min-w-0 flex-1 text-muted-foreground">
        舊位置 <span class="font-mono text-xs break-all">{{ state.previous }}</span> 還保留搬移前的資料。確認新位置一切正常後可以刪除。
      </span>
      <Button size="sm" variant="outline" :disabled="busy || running" @click="confirmDelete = true">
        <Trash2 class="size-4" aria-hidden="true" />刪除舊位置的資料…
      </Button>
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <Button variant="outline" size="sm" :disabled="!inTauri() || busy || running || !!state?.pendingTarget" @click="pick">
        <Loader2 v-if="busy && !candidate" class="size-4 animate-spin" aria-hidden="true" /><FolderInput v-else class="size-4" aria-hidden="true" />變更位置…
      </Button>
      <span class="text-xs text-muted-foreground">可以搬到其他磁碟，例如空間較大的 D 槽。</span>
    </div>

    <div v-if="running && job" class="flex flex-col gap-1.5" role="status">
      <p class="text-xs text-muted-foreground">{{ job.stage ?? "準備搬移" }}（搬移期間請不要拔除磁碟）</p>
      <Progress :model-value="Math.round((job.progress ?? 0) * 100)" class="h-1.5" />
    </div>
  </div>

  <Dialog :open="!!candidate" @update:open="(o) => !o && (candidate = null)">
    <DialogContent class="sm:max-w-lg">
      <DialogHeader>
        <DialogTitle>把資料搬到這裡？</DialogTitle>
        <DialogDescription class="font-mono text-xs break-all">{{ candidate?.target }}</DialogDescription>
      </DialogHeader>
      <dl v-if="candidate" class="grid grid-cols-[7rem_minmax(0,1fr)] gap-y-1.5 text-sm">
        <dt class="text-muted-foreground">要複製的資料</dt><dd>約 {{ formatBytes(candidate.bytes) }}</dd>
        <dt class="text-muted-foreground">磁碟可用空間</dt><dd>{{ formatBytes(candidate.freeBytes) }}</dd>
      </dl>
      <p v-for="w in candidate?.warnings ?? []" :key="w" class="flex items-start gap-1.5 text-xs text-warning">
        <AlertTriangle class="mt-px size-3.5 shrink-0" aria-hidden="true" />{{ w }}
      </p>
      <ul class="list-disc space-y-1 pl-5 text-xs text-muted-foreground">
        <li>會先<strong>複製</strong>資料，完成後重新啟動才改用新位置。原本的資料會保留，確認沒問題後可以在這裡刪除。</li>
        <li>複製期間可以繼續瀏覽，但不能錄音或開始新的作業。</li>
        <li>重新啟動後 AI 引擎會自動重建執行環境（使用已複製的檔案，不需要重新下載）。</li>
        <li>Ollama 的摘要模型由 Ollama 管理，不會一起搬移。</li>
        <li>解除安裝時「刪除應用程式數據」不會刪除自訂位置的資料，需要自行刪除。</li>
      </ul>
      <DialogFooter>
        <Button variant="ghost" @click="candidate = null">取消</Button>
        <Button :disabled="busy" @click="start">開始複製</Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>

  <Dialog :open="confirmDelete" @update:open="(o) => !busy && (confirmDelete = o)">
    <DialogContent class="sm:max-w-md">
      <DialogHeader>
        <DialogTitle>刪除舊位置的資料？</DialogTitle>
        <DialogDescription>
          會刪除 <span class="font-mono text-xs break-all">{{ state?.previous }}</span> 裡搬移前的會議、模型、AI 引擎與資料庫。目前使用中的資料不受影響。這個動作無法復原。
        </DialogDescription>
      </DialogHeader>
      <DialogFooter>
        <Button variant="ghost" :disabled="busy" @click="confirmDelete = false">取消</Button>
        <Button variant="destructive" :disabled="busy" @click="deletePrevious">
          <Loader2 v-if="busy" class="size-4 animate-spin" aria-hidden="true" />刪除
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
