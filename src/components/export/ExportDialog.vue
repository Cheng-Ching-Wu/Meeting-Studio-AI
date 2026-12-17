<script setup lang="ts">
// Export a meeting (F-11): pick a format and the content, check the
// preview, choose where to save. Writing runs as a background job.
import { computed, ref, watch } from "vue";
import { save } from "@tauri-apps/plugin-dialog";
import { useLocalStorage, watchDebounced } from "@vueuse/core";
import { toast } from "vue-sonner";
import { AlertTriangle, Download, Loader2 } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { applicableOptions, DEFAULT_EXPORT, EXPORT_FORMATS, exportProblem } from "@/lib/exporting";
import { ipc, IpcError } from "@/lib/ipc";
import { useJobsStore } from "@/stores/jobs";
import type { ExportOptions, ExportPreview, JobView } from "@/types/backend";

const props = defineProps<{ meetingId: string | null }>();
const emit = defineEmits<{ close: [] }>();
const jobs = useJobsStore();

// Remembered between exports; merged so new options get their defaults.
const stored = useLocalStorage<Partial<ExportOptions>>("export.options", {});
const options = ref<ExportOptions>({ ...DEFAULT_EXPORT, ...stored.value });
watch(options, (o) => (stored.value = { ...o }), { deep: true });

const preview = ref<ExportPreview | null>(null);
const previewError = ref<string | null>(null);
const loading = ref(false);
const starting = ref(false);
const shown = computed(() => applicableOptions(options.value.format));
const problem = computed(() => exportProblem(options.value));

let attempt = 0;
async function loadPreview() {
  const id = props.meetingId;
  if (!id || problem.value) return;
  const mine = ++attempt;
  loading.value = true;
  try {
    const p = await ipc.exportPreview(id, { ...options.value });
    if (mine === attempt) {
      preview.value = p;
      previewError.value = null;
    }
  } catch (e) {
    if (mine === attempt) previewError.value = e instanceof IpcError ? e.message : "無法產生預覽";
  } finally {
    if (mine === attempt) loading.value = false;
  }
}

watch(
  () => props.meetingId,
  (id) => {
    preview.value = null;
    previewError.value = null;
    if (id) void loadPreview();
  },
  { immediate: true },
);
watchDebounced(options, loadPreview, { debounce: 300, deep: true });

/** Tells the user when the job ends, after this dialog has closed. */
function follow(job: JobView, fileName: string) {
  const stop = watch(
    () => jobs.jobs.find((j) => j.id === job.id)?.status,
    (status) => {
      if (status === "succeeded") {
        stop();
        toast.success(`已匯出「${fileName}」`, {
          action: {
            label: "在資料夾中顯示",
            onClick: () => void ipc.exportReveal(job.id).catch((e) => toast.error(e instanceof IpcError ? e.message : "無法開啟資料夾")),
          },
        });
      } else if (status === "failed" || status === "cancelled" || status === "interrupted") {
        stop();
        const failed = jobs.jobs.find((j) => j.id === job.id);
        if (status === "failed") toast.error(failed?.errorMessage ?? "匯出失敗");
      }
    },
    { immediate: true },
  );
}

async function exportNow() {
  const id = props.meetingId;
  const p = preview.value;
  if (!id || !p || problem.value || starting.value) return;
  const format = EXPORT_FORMATS.find((f) => f.value === options.value.format)!;
  const ext = format.value;
  let path = await save({ defaultPath: p.fileName, filters: [{ name: format.filter, extensions: [ext] }] });
  if (!path) return;
  if (!path.toLowerCase().endsWith(`.${ext}`)) path = `${path}.${ext}`;
  starting.value = true;
  try {
    const job = await ipc.exportStart({ meetingId: id, options: { ...options.value }, path });
    jobs.upsert(job);
    follow(job, path.split(/[\\/]/).pop() ?? p.fileName);
    emit("close");
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "無法開始匯出");
  } finally {
    starting.value = false;
  }
}

const CONTENT = [
  { key: "includeInfo", label: "會議資訊", hint: "日期、長度、講者、標籤、備註（JSON 另含多個音檔的各段資訊）" },
  { key: "includeSummary", label: "摘要" },
  { key: "includeTranscript", label: "逐字稿" },
] as const;
</script>

<template>
  <Dialog :open="!!meetingId" @update:open="(o) => !o && emit('close')">
    <DialogContent class="flex max-h-[90vh] flex-col sm:max-w-3xl">
      <DialogHeader>
        <DialogTitle>匯出會議</DialogTitle>
        <DialogDescription>匯出目前版本的逐字稿與目前的摘要。設定會記住，下次沿用。</DialogDescription>
      </DialogHeader>

      <div class="grid min-h-0 flex-1 gap-4 sm:grid-cols-[15rem_minmax(0,1fr)]">
        <div class="flex flex-col gap-4 overflow-y-auto">
          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">格式</legend>
            <label v-for="f in EXPORT_FORMATS" :key="f.value" class="flex items-start gap-2 text-sm">
              <input v-model="options.format" type="radio" name="export-format" class="mt-1 accent-primary" :value="f.value" />
              <span>{{ f.label }}<span class="block text-xs text-muted-foreground">{{ f.hint }}</span></span>
            </label>
          </fieldset>

          <fieldset v-if="shown.content" class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">內容</legend>
            <label v-for="c in CONTENT" :key="c.key" class="flex items-start gap-2 text-sm">
              <input v-model="options[c.key]" type="checkbox" class="mt-1 accent-primary" />
              <span>{{ c.label }}<span v-if="'hint' in c" class="block text-xs text-muted-foreground">{{ c.hint }}</span></span>
            </label>
          </fieldset>

          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">顯示</legend>
            <label class="flex items-center gap-2 text-sm">
              <input v-model="options.speakers" type="checkbox" class="accent-primary" />講者名稱
            </label>
            <label v-if="shown.timestamps" class="flex items-center gap-2 text-sm">
              <input v-model="options.timestamps" type="checkbox" class="accent-primary" />逐字稿時間戳記
            </label>
            <label v-if="shown.citations" class="flex items-center gap-2 text-sm">
              <input v-model="options.citations" type="checkbox" class="accent-primary" />摘要引用的時間點
            </label>
          </fieldset>

          <div v-if="shown.srtLineChars" class="flex flex-col gap-1.5">
            <Label for="srt-chars">字幕每行字數</Label>
            <Input id="srt-chars" v-model.number="options.srtLineChars" type="number" min="8" max="60" class="h-8 w-24" />
            <p class="text-xs text-muted-foreground">每則字幕最多兩行，過長的段落會依標點拆成多則，時間依字數分配。</p>
          </div>
        </div>

        <div class="flex min-h-0 flex-col gap-2">
          <div class="flex items-center gap-2 text-xs text-muted-foreground">
            <span class="font-medium text-foreground">預覽</span>
            <span v-if="options.format === 'docx'">（Word 版面以文字呈現）</span>
            <Loader2 v-if="loading" class="size-3.5 animate-spin" aria-label="更新中" />
          </div>
          <ul v-if="preview?.notes.length" class="flex flex-col gap-1">
            <li v-for="n in preview.notes" :key="n" class="flex items-start gap-1.5 text-xs text-warning">
              <AlertTriangle class="mt-px size-3.5 shrink-0" aria-hidden="true" />{{ n }}
            </li>
          </ul>
          <p v-if="problem || previewError" role="alert" class="text-xs text-destructive">{{ problem ?? previewError }}</p>
          <pre
            class="selectable min-h-48 flex-1 overflow-auto whitespace-pre-wrap break-words rounded-md border border-border bg-muted/40 p-3 font-mono text-xs"
            aria-label="匯出預覽"
          >{{ preview?.text ?? "" }}<template v-if="preview?.truncated">

…（預覽只顯示開頭，完整內容會寫入檔案）</template></pre>
          <p v-if="preview" class="truncate text-xs text-muted-foreground" :title="preview.fileName">建議檔名：{{ preview.fileName }}</p>
        </div>
      </div>

      <DialogFooter>
        <Button variant="ghost" @click="emit('close')">取消</Button>
        <Button :disabled="!preview || !!problem || starting" @click="exportNow">
          <Download class="size-4" aria-hidden="true" />匯出…
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
