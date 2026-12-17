<script setup lang="ts">
// Backup and restore (F-12). A backup is one ZIP with the database and the
// meetings folder; restoring is checked first and applied at the next start.
import { computed, onMounted, ref, watch } from "vue";
import { open, save } from "@tauri-apps/plugin-dialog";
import { toast } from "vue-sonner";
import { AlertTriangle, ArchiveRestore, DatabaseBackup, FolderOpen, Loader2, RotateCw } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Progress } from "@/components/ui/progress";
import { formatBytes } from "@/lib/format";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { isActive } from "@/lib/jobs";
import { useJobsStore } from "@/stores/jobs";
import type { BackupInfo, RestoreState } from "@/types/backend";

const jobs = useJobsStore();
const state = ref<RestoreState | null>(null);
const jobId = ref<string | null>(null);
const job = computed(() => jobs.jobs.find((j) => j.id === jobId.value) ?? null);
const running = computed(() => !!job.value && isActive(job.value));
/** What the running job is doing, for the button labels. */
const mode = ref<"backup" | "restore" | null>(null);

const candidate = ref<{ path: string; info: BackupInfo } | null>(null);
const starting = ref(false);
const restarting = ref(false);

function message(e: unknown, fallback: string) {
  return e instanceof IpcError ? e.message : fallback;
}

async function refreshState() {
  if (!inTauri()) return;
  state.value = await ipc.restoreState().catch(() => null);
}
onMounted(refreshState);

watch(
  () => job.value?.status,
  (status) => {
    if (!status || isActive(job.value!)) return;
    if (status === "succeeded") {
      if (mode.value === "backup") toast.success("備份完成");
      else toast.success("備份檔已檢查完成", { description: "重新啟動應用程式後會換成備份的資料。" });
    } else if (status === "failed") {
      toast.error(mode.value === "backup" ? "備份失敗" : "無法還原", { description: job.value?.errorMessage ?? undefined });
    }
    void refreshState();
  },
);

async function backupNow() {
  const name = await ipc.backupSuggestedName().catch(() => "Meeting Studio 備份.zip");
  let path = await save({ defaultPath: name, filters: [{ name: "ZIP 壓縮檔", extensions: ["zip"] }] });
  if (!path) return;
  if (!path.toLowerCase().endsWith(".zip")) path = `${path}.zip`;
  starting.value = true;
  try {
    const j = await ipc.backupStart(path);
    jobs.upsert(j);
    jobId.value = j.id;
    mode.value = "backup";
  } catch (e) {
    toast.error(message(e, "無法開始備份"));
  } finally {
    starting.value = false;
  }
}

async function pickBackup() {
  const path = await open({ multiple: false, directory: false, filters: [{ name: "Meeting Studio 備份", extensions: ["zip"] }] });
  if (typeof path !== "string") return;
  try {
    candidate.value = { path, info: await ipc.backupInspect(path) };
  } catch (e) {
    toast.error(message(e, "無法讀取備份檔"));
  }
}

async function restoreNow() {
  const c = candidate.value;
  if (!c || starting.value) return;
  starting.value = true;
  try {
    const j = await ipc.restoreStart(c.path);
    jobs.upsert(j);
    jobId.value = j.id;
    mode.value = "restore";
    candidate.value = null;
  } catch (e) {
    toast.error(message(e, "無法開始還原"));
  } finally {
    starting.value = false;
  }
}

async function restart() {
  restarting.value = true;
  try {
    await ipc.appRestart();
  } catch (e) {
    restarting.value = false;
    toast.error(message(e, "無法重新啟動"));
  }
}

async function cancelRestore() {
  try {
    await ipc.restoreCancel();
    toast.success("已取消還原");
  } catch (e) {
    toast.error(message(e, "無法取消還原"));
  }
  await refreshState();
}

function when(iso: string) {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("zh-TW", { hour12: false });
}
</script>

<template>
  <Card class="gap-3 py-4">
    <CardHeader class="px-4">
      <CardTitle class="text-sm">備份與還原</CardTitle>
      <CardDescription>備份包含所有會議、逐字稿、摘要、設定與音訊檔，存成一個 ZIP。模型不包含在內，還原後可在模型頁重新下載。</CardDescription>
    </CardHeader>
    <CardContent class="flex flex-col gap-3 px-4 text-sm">
      <div v-if="state?.pending" role="status" class="flex flex-wrap items-center gap-2 rounded-md border border-warning/50 bg-warning/10 p-3">
        <AlertTriangle class="size-4 shrink-0 text-warning" aria-hidden="true" />
        <span class="min-w-0 flex-1">備份檔已檢查完成，重新啟動後會換成備份的資料；目前的資料會另外保留一份。</span>
        <Button size="sm" :disabled="restarting" @click="restart">
          <Loader2 v-if="restarting" class="size-4 animate-spin" aria-hidden="true" /><RotateCw v-else class="size-4" aria-hidden="true" />立即重新啟動
        </Button>
        <Button size="sm" variant="ghost" :disabled="restarting" @click="cancelRestore">取消還原</Button>
      </div>

      <div class="flex flex-wrap gap-2">
        <Button variant="outline" size="sm" :disabled="!inTauri() || running || starting" @click="backupNow">
          <DatabaseBackup class="size-4" aria-hidden="true" />建立備份…
        </Button>
        <Button variant="outline" size="sm" :disabled="!inTauri() || running || starting || !!state?.pending" @click="pickBackup">
          <ArchiveRestore class="size-4" aria-hidden="true" />從備份還原…
        </Button>
      </div>

      <div v-if="running && job" class="flex flex-col gap-1.5" role="status">
        <p class="text-xs text-muted-foreground">{{ job.stage ?? (mode === "backup" ? "準備備份" : "準備還原") }}</p>
        <Progress :model-value="Math.round((job.progress ?? 0) * 100)" class="h-1.5" />
      </div>

      <p v-if="state?.kept.length" class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        先前還原時保留的資料：{{ state.kept.join("、") }}（在資料目錄中，確認不需要後可自行刪除）
        <Button variant="link" size="sm" class="h-auto p-0 text-xs" @click="ipc.openFolder('data')">
          <FolderOpen class="size-3.5" aria-hidden="true" />開啟資料目錄
        </Button>
      </p>
    </CardContent>
  </Card>

  <Dialog :open="!!candidate" @update:open="(o) => !o && (candidate = null)">
    <DialogContent class="sm:max-w-md">
      <DialogHeader>
        <DialogTitle>從這個備份還原？</DialogTitle>
        <DialogDescription>會先完整檢查備份檔，確認無誤後，重新啟動應用程式時才換成備份的資料。</DialogDescription>
      </DialogHeader>
      <dl v-if="candidate" class="grid grid-cols-[7rem_minmax(0,1fr)] gap-y-1.5 text-sm">
        <dt class="text-muted-foreground">建立時間</dt><dd>{{ when(candidate.info.createdAt) }}</dd>
        <dt class="text-muted-foreground">會議數</dt><dd>{{ candidate.info.meetingCount }} 場</dd>
        <dt class="text-muted-foreground">檔案</dt><dd>{{ candidate.info.fileCount }} 個，共 {{ formatBytes(candidate.info.totalBytes) }}</dd>
        <dt class="text-muted-foreground">建立的版本</dt><dd>{{ candidate.info.appVersion }}（資料庫結構 v{{ candidate.info.schemaVersion }}）</dd>
      </dl>
      <p v-if="candidate?.info.needsUpgrade" class="text-xs text-muted-foreground">這是較舊版本的備份，還原後會自動升級資料庫結構。</p>
      <p class="flex items-start gap-1.5 text-xs text-warning">
        <AlertTriangle class="mt-px size-3.5 shrink-0" aria-hidden="true" />
        目前的會議會被備份的內容取代。目前的資料不會刪除，會移到資料目錄中的「pre-restore-日期時間」資料夾。
      </p>
      <DialogFooter>
        <Button variant="ghost" @click="candidate = null">取消</Button>
        <Button :disabled="starting" @click="restoreNow">檢查並準備還原</Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
