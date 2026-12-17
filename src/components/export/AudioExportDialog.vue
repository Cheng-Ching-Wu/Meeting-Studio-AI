<script setup lang="ts">
// Save a meeting's audio (docs/AUDIO_DOWNLOAD_PLAN.md): the whole meeting
// or each track, as is or converted. Writing runs as a background job.
import { computed, ref, watch } from "vue";
import { open, save } from "@tauri-apps/plugin-dialog";
import { useLocalStorage } from "@vueuse/core";
import { toast } from "vue-sonner";
import { AlertTriangle, Download, Loader2 } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import {
  AUDIO_BITRATES,
  AUDIO_FORMATS,
  contentChoices,
  DEFAULT_BITRATE,
  estimatedBytes,
  filesFor,
  formatLabel,
  outputExtension,
  outputName,
  totalBytes,
} from "@/lib/audioExport";
import { formatBytes } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { useJobsStore } from "@/stores/jobs";
import type { AudioExportContent, AudioExportFormat, AudioExportOptions, JobView } from "@/types/backend";

const props = defineProps<{ meetingId: string | null }>();
const emit = defineEmits<{ close: [] }>();
const jobs = useJobsStore();

// Format and quality are remembered between downloads.
const format = useLocalStorage<AudioExportFormat>("audioExport.format", "original");
const bitrate = useLocalStorage<number>("audioExport.bitrateKbps", DEFAULT_BITRATE);
if (!AUDIO_FORMATS.some((f) => f.value === format.value)) format.value = "original";
if (!AUDIO_BITRATES.some((b) => b.value === bitrate.value)) bitrate.value = DEFAULT_BITRATE;

const options = ref<AudioExportOptions | null>(null);
const loadError = ref<string | null>(null);
const content = ref<AudioExportContent>("full");
const starting = ref(false);

watch(
  () => props.meetingId,
  async (id) => {
    options.value = null;
    loadError.value = null;
    if (!id) return;
    try {
      const o = await ipc.audioExportOptions(id);
      if (id !== props.meetingId) return;
      options.value = o;
      content.value = contentChoices(o)[0] ?? "full";
    } catch (e) {
      if (id === props.meetingId) loadError.value = e instanceof IpcError ? e.message : "無法讀取這場會議的音檔";
    }
  },
  { immediate: true },
);

const choices = computed(() => (options.value ? contentChoices(options.value) : []));
const files = computed(() => (options.value ? filesFor(options.value, content.value) : []));
const converted = computed(() => format.value !== "original");
const total = computed(() => totalBytes(files.value, format.value, bitrate.value));
const missing = computed(() => files.value.find((f) => f.missing) ?? null);
const problem = computed(() => {
  if (loadError.value) return loadError.value;
  if (options.value && !choices.value.length) return "這場會議沒有可以下載的音檔";
  if (missing.value) return `找不到音檔，請確認資料所在的磁碟已連接`;
  return null;
});

const CONTENT_LABEL: Record<AudioExportContent, { label: string; hint: string }> = {
  full: { label: "完整會議", hint: "一個檔案" },
  tracks: { label: "各音軌分開", hint: "每個音軌一個檔案，存到選擇的資料夾" },
};

/** What "各音軌分開" means for this meeting. */
const tracksHint = computed(() => {
  const t = options.value?.tracks ?? [];
  return t.length ? `${t.length} 個檔案：${t.map((f) => f.label).join("、")}` : CONTENT_LABEL.tracks.hint;
});

/** Tells the user when the job ends, after this dialog has closed. */
function follow(job: JobView, what: string) {
  const stop = watch(
    () => jobs.jobs.find((j) => j.id === job.id)?.status,
    (status) => {
      if (status === "succeeded") {
        stop();
        toast.success(`已下載${what}`, {
          action: {
            label: "在資料夾中顯示",
            onClick: () => void ipc.exportReveal(job.id).catch((e) => toast.error(e instanceof IpcError ? e.message : "無法開啟資料夾")),
          },
        });
      } else if (status === "failed" || status === "cancelled" || status === "interrupted") {
        stop();
        const failed = jobs.jobs.find((j) => j.id === job.id);
        if (status === "failed") toast.error(failed?.errorMessage ?? "下載音檔失敗");
      }
    },
    { immediate: true },
  );
}

async function download() {
  const id = props.meetingId;
  const first = files.value[0];
  if (!id || !first || problem.value || starting.value) return;
  let path: string | null;
  let what: string;
  if (content.value === "full") {
    const ext = outputExtension(first, format.value);
    path = await save({ defaultPath: outputName(first, format.value), filters: [{ name: `${ext.toUpperCase()} 音檔`, extensions: [ext] }] });
    if (path && !path.toLowerCase().endsWith(`.${ext}`)) path = `${path}.${ext}`;
    what = `「${path?.split(/[\\/]/).pop() ?? outputName(first, format.value)}」`;
  } else {
    const picked = await open({ directory: true, title: "選擇要存放音軌的資料夾" });
    path = typeof picked === "string" ? picked : null;
    what = ` ${files.value.length} 個音軌`;
  }
  if (!path) return;
  starting.value = true;
  try {
    const job = await ipc.audioExportStart({
      meetingId: id,
      content: content.value,
      format: format.value,
      bitrateKbps: converted.value ? bitrate.value : undefined,
      path,
    });
    jobs.upsert(job);
    follow(job, what);
    emit("close");
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "無法開始下載音檔");
  } finally {
    starting.value = false;
  }
}
</script>

<template>
  <Dialog :open="!!meetingId" @update:open="(o) => !o && emit('close')">
    <DialogContent class="sm:max-w-lg">
      <DialogHeader>
        <DialogTitle>下載音檔</DialogTitle>
        <DialogDescription>把這場會議的音檔存到其他位置。格式與音質會記住，下次沿用。</DialogDescription>
      </DialogHeader>

      <div v-if="!options && !loadError" class="flex items-center gap-2 py-6 text-sm text-muted-foreground">
        <Loader2 class="size-4 animate-spin" aria-hidden="true" />讀取音檔資訊…
      </div>

      <div v-else-if="options" class="flex flex-col gap-4">
        <fieldset v-if="choices.length" class="flex flex-col gap-1.5">
          <legend class="mb-1 text-xs font-medium">內容</legend>
          <label v-for="c in choices" :key="c" class="flex items-start gap-2 text-sm">
            <input v-model="content" type="radio" name="audio-content" class="mt-1 accent-primary" :value="c" />
            <span>
              {{ CONTENT_LABEL[c].label }}
              <span class="block text-xs text-muted-foreground">{{ c === "tracks" ? tracksHint : CONTENT_LABEL[c].hint }}</span>
            </span>
          </label>
          <p v-if="!options.full" class="text-xs text-muted-foreground">這場會議保留為多個音軌，目前只能分開下載。</p>
        </fieldset>

        <fieldset class="flex flex-col gap-1.5">
          <legend class="mb-1 text-xs font-medium">格式</legend>
          <label v-for="f in AUDIO_FORMATS" :key="f.value" class="flex items-start gap-2 text-sm">
            <input v-model="format" type="radio" name="audio-format" class="mt-1 accent-primary" :value="f.value" />
            <span>
              {{ f.label }}
              <template v-if="f.value === 'original' && files.length">
                · {{ [...new Set(files.map(formatLabel))].join("、") }}
              </template>
              <span class="block text-xs text-muted-foreground">{{ f.hint }}</span>
            </span>
          </label>
        </fieldset>

        <fieldset v-if="converted" class="flex flex-col gap-1.5">
          <legend class="mb-1 text-xs font-medium">音質</legend>
          <label v-for="b in AUDIO_BITRATES" :key="b.value" class="flex items-center gap-2 text-sm">
            <input v-model="bitrate" type="radio" name="audio-bitrate" class="accent-primary" :value="b.value" />{{ b.label }}
          </label>
          <p class="text-xs text-muted-foreground">會議語音用標準音質就很清楚。轉換時間依錄音長度而定，可以在背景作業中查看進度。</p>
        </fieldset>

        <div class="flex flex-col gap-1 rounded-md border border-border bg-muted/40 px-3 py-2 text-xs">
          <p v-for="f in files" :key="f.stem" class="flex items-center gap-2">
            <AlertTriangle v-if="f.missing" class="size-3.5 shrink-0 text-destructive" aria-label="找不到檔案" />
            <span class="min-w-0 flex-1 truncate" :title="outputName(f, format)">{{ outputName(f, format) }}</span>
            <span class="shrink-0 text-muted-foreground">
              {{ converted ? "約 " : "" }}{{ formatBytes(estimatedBytes(f, format, bitrate)) }}
            </span>
          </p>
          <p v-if="files.length > 1" class="border-t border-border pt-1 text-muted-foreground">
            合計{{ converted ? "約 " : " " }}{{ formatBytes(total) }}
          </p>
        </div>
      </div>

      <p v-if="problem" role="alert" class="text-xs text-destructive">{{ problem }}</p>

      <DialogFooter>
        <Button variant="ghost" @click="emit('close')">取消</Button>
        <Button :disabled="!options || !files.length || !!problem || starting" @click="download">
          <Download class="size-4" aria-hidden="true" />{{ content === "tracks" ? "選擇資料夾…" : "下載…" }}
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
