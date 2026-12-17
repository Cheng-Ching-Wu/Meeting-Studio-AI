<script setup lang="ts">
// The mini window's page: the recording (timer, levels, pause, stop) and up
// to two background jobs. It closes itself once everything has finished,
// bringing the main window back, unless something failed.
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { refDebounced } from "@vueuse/core";
import {
  Archive,
  AudioLines,
  CircleCheck,
  Download,
  FileOutput,
  FileText,
  Maximize2,
  Package,
  Pause,
  Play,
  Square,
  TriangleAlert,
  Users,
} from "@lucide/vue";
import { Button } from "@/components/ui/button";
import LevelMeter from "@/components/recording/LevelMeter.vue";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { formatClock } from "@/lib/format";
import { jobLabel, STATUS_LABEL, stageLabel } from "@/lib/jobs";
import { DONE_CLOSE_MS, jobRoute, miniJobs, outcome, progressPercent } from "@/lib/miniWindow";
import { TRACK_LABEL } from "@/lib/recording";
import { useJobsStore } from "@/stores/jobs";
import { useRecordingStore } from "@/stores/recording";
import type { JobKind, JobView } from "@/types/backend";

const rec = useRecordingStore();
const jobs = useJobsStore();

const KIND_ICON: Record<JobKind, typeof AudioLines> = {
  import: Package,
  transcribe: AudioLines,
  diarize: Users,
  summarize: FileText,
  model_download: Download,
  export: FileOutput,
  backup: Archive,
};

const list = computed(() => miniJobs(jobs.jobs));
const label = (j: JobView) => `${jobLabel(j)}${jobs.titleSuffix(j)}`;
const stage = (j: JobView) => (j.status === "queued" ? STATUS_LABEL.queued : (stageLabel(j.stage) ?? STATUS_LABEL[j.status]));

// -- recording ---------------------------------------------------------------
const busy = ref(false);
const confirmingStop = ref(false);
const error = ref<string | null>(null);
const notices = computed(() => {
  const v = rec.view;
  if (!v) return [];
  const out = [...rec.warnings];
  if (v.interruption) out.unshift(v.interruption.message.split("\n")[0] ?? v.interruption.message);
  if (v.diskLow) out.push("磁碟空間快不夠了，請盡快停止錄音或清出空間。");
  return out;
});

function failed(e: unknown, fallback: string) {
  error.value = e instanceof IpcError ? e.message : fallback;
}

async function togglePause() {
  if (!rec.view) return;
  const paused = rec.view.paused;
  busy.value = true;
  error.value = null;
  try {
    rec.apply(paused ? await ipc.recordingResume() : await ipc.recordingPause());
  } catch (e) {
    failed(e, paused ? "無法繼續錄音" : "無法暫停");
  } finally {
    busy.value = false;
  }
}

async function stop() {
  busy.value = true;
  error.value = null;
  try {
    const report = await ipc.recordingStop();
    rec.finalizeJobId = report.job?.id ?? null;
    rec.apply(null);
    await jobs.refresh();
  } catch (e) {
    failed(e, "無法停止錄音");
  } finally {
    busy.value = false;
    confirmingStop.value = false;
  }
}

// -- finishing ---------------------------------------------------------------
/** Jobs that were active while this window was open. */
const seen = reactive(new Set<string>());
const sawRecording = ref(false);
watch(
  () => [rec.active, list.value.total] as const,
  () => {
    if (rec.active) sawRecording.value = true;
    for (const j of jobs.active) seen.add(j.id);
  },
  { immediate: true },
);

// A stopped recording's finalize job arrives a moment after the recording ends.
const idle = computed(() => !rec.active && list.value.total === 0);
const settledIdle = refDebounced(idle, 800);
const done = computed(() => idle.value && settledIdle.value);
const result = computed(() => outcome(jobs.jobs, seen));
const firstFailed = computed(() => result.value.failed[0] ?? null);
const doneMeeting = computed(() => result.value.succeeded.find((j) => j.meetingId) ?? null);
let closeTimer: ReturnType<typeof setTimeout> | undefined;

watch(done, (isDone) => {
  clearTimeout(closeTimer);
  if (!isDone || !inTauri()) return;
  // Opened with nothing to show: just go away.
  if (!seen.size && !sawRecording.value) return void ipc.miniWindowClose(false);
  if (!result.value.failed.length) closeTimer = setTimeout(() => void ipc.miniWindowClose(true), DONE_CLOSE_MS);
});

function expand(route: string | null = null) {
  clearTimeout(closeTimer);
  const to = route ?? (rec.active ? "/recording" : list.value.rows[0] ? jobRoute(list.value.rows[0]) : null);
  if (inTauri()) void ipc.miniWindowExpand(to);
}

// -- window size follows the content ------------------------------------------
const root = ref<HTMLElement | null>(null);
let observer: ResizeObserver | undefined;
onMounted(() => {
  document.documentElement.classList.add("overflow-hidden");
  observer = new ResizeObserver(() => {
    const h = root.value?.getBoundingClientRect().height;
    if (h && inTauri()) void ipc.miniWindowFit(Math.ceil(h)).catch(() => {});
  });
  if (root.value) observer.observe(root.value);
});
onBeforeUnmount(() => {
  observer?.disconnect();
  clearTimeout(closeTimer);
});
</script>

<template>
  <div ref="root" class="flex w-full flex-col gap-3 bg-card px-3.5 pt-2.5 pb-3.5 text-card-foreground select-none">
    <!-- finished -->
    <template v-if="done">
      <div class="flex items-center gap-2.5" data-tauri-drag-region>
        <TriangleAlert v-if="result.failed.length" class="size-4.5 text-warning" aria-hidden="true" />
        <CircleCheck v-else class="size-4.5 text-success" aria-hidden="true" />
        <span class="text-sm font-semibold" data-tauri-drag-region>
          {{ result.failed.length ? `${result.failed.length} 項沒有完成` : "全部完成" }}
        </span>
        <span class="flex-1" data-tauri-drag-region />
        <Button variant="ghost" size="icon-sm" aria-label="展開主視窗" @click="expand(null)"><Maximize2 /></Button>
      </div>
      <p v-if="firstFailed" class="text-xs leading-relaxed text-muted-foreground">
        {{ label(firstFailed) }}：{{ firstFailed.errorMessage ?? STATUS_LABEL[firstFailed.status] }}
      </p>
      <p v-else class="text-xs text-muted-foreground" role="status">精簡視窗即將關閉，回到主視窗。</p>
      <Button v-if="firstFailed" size="sm" variant="outline" @click="expand(jobRoute(firstFailed))">查看詳情</Button>
      <Button v-else-if="doneMeeting" size="sm" variant="link" class="h-auto self-start p-0" @click="expand(jobRoute(doneMeeting))">
        打開{{ doneMeeting.meetingTitle ? `「${doneMeeting.meetingTitle}」` : "會議" }}
      </Button>
    </template>

    <template v-else>
      <!-- recording -->
      <template v-if="rec.view">
        <div class="flex items-center gap-2.5" data-tauri-drag-region>
          <span
            class="size-2.5 rounded-full"
            :class="rec.view.paused ? 'bg-muted-foreground' : 'animate-pulse bg-destructive'"
            aria-hidden="true"
          />
          <span class="text-sm font-medium" :class="rec.view.paused ? 'text-muted-foreground' : 'text-destructive'" data-tauri-drag-region>
            {{ rec.view.paused ? "已暫停" : "錄音中" }}
          </span>
          <span class="font-mono text-xl font-semibold tabular-nums" data-tauri-drag-region>{{ formatClock(rec.view.recordedMs) }}</span>
          <span class="flex-1" data-tauri-drag-region />
          <Button variant="ghost" size="icon-sm" aria-label="展開主視窗" @click="expand('/recording')"><Maximize2 /></Button>
        </div>

        <ul v-if="notices.length" class="flex flex-col gap-1.5" role="status">
          <li
            v-for="n in notices"
            :key="n"
            class="flex items-start gap-2 rounded-md border border-warning/30 bg-warning/10 px-2.5 py-2 text-xs leading-relaxed text-warning"
          >
            <TriangleAlert class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />{{ n }}
          </li>
        </ul>

        <template v-if="confirmingStop">
          <div>
            <p class="text-sm font-semibold">要停止錄音嗎？</p>
            <p class="mt-1 text-xs leading-relaxed text-muted-foreground">停止後會開始整理錄音，完成後可在「歷史紀錄」找到。</p>
          </div>
          <div class="flex gap-2">
            <Button variant="outline" size="sm" class="flex-1" :disabled="busy" @click="confirmingStop = false">繼續錄音</Button>
            <Button variant="destructive" size="sm" class="flex-1" :disabled="busy" @click="stop">停止錄音</Button>
          </div>
        </template>
        <template v-else>
          <div class="flex flex-col gap-1.5">
            <div v-for="t in rec.view.tracks" :key="t.track" class="flex items-center gap-2.5">
              <span class="w-14 shrink-0 text-xs text-muted-foreground">{{ TRACK_LABEL[t.track] }}</span>
              <LevelMeter class="flex-1" :peak="t.peak" :rms="t.rms" :label="`${TRACK_LABEL[t.track]}音量`" :disabled="rec.view.paused" />
            </div>
          </div>
          <div class="flex gap-2">
            <Button variant="outline" size="sm" class="flex-1" :disabled="busy" @click="togglePause">
              <Play v-if="rec.view.paused" />
              <Pause v-else />
              {{ rec.view.paused ? "繼續" : "暫停" }}
            </Button>
            <Button
              variant="outline"
              size="sm"
              class="flex-1 border-destructive/40 text-destructive hover:bg-destructive/10 hover:text-destructive"
              :disabled="busy"
              @click="confirmingStop = true"
            >
              <Square />停止
            </Button>
          </div>
        </template>
        <p v-if="error" class="text-xs text-destructive" role="alert">{{ error }}</p>
      </template>

      <!-- jobs -->
      <template v-if="list.total">
        <div v-if="rec.view" class="h-px bg-border" />
        <div v-else class="flex items-center gap-2" data-tauri-drag-region>
          <span class="text-sm font-semibold" data-tauri-drag-region>背景處理中</span>
          <span class="text-xs text-muted-foreground" data-tauri-drag-region>{{ list.total }} 項</span>
          <span class="flex-1" data-tauri-drag-region />
          <Button variant="ghost" size="icon-sm" aria-label="展開主視窗" @click="expand(null)"><Maximize2 /></Button>
        </div>

        <!-- beside a recording each job is one line -->
        <template v-if="rec.view">
          <button
            v-for="j in list.rows"
            :key="j.id"
            type="button"
            class="-mx-1 flex items-center gap-2 rounded px-1 py-0.5 text-left text-xs hover:bg-accent"
            @click="expand(jobRoute(j))"
          >
            <component :is="KIND_ICON[j.kind]" class="size-3.5 shrink-0 text-primary" aria-hidden="true" />
            <span class="min-w-0 flex-1 truncate">{{ label(j) }}</span>
            <span class="shrink-0 text-muted-foreground">{{ stage(j) }}</span>
            <span v-if="progressPercent(j) !== null" class="w-8 shrink-0 text-right font-mono text-muted-foreground tabular-nums">{{ progressPercent(j) }}%</span>
          </button>
        </template>
        <template v-else>
          <div v-for="(j, i) in list.rows" :key="j.id" class="flex flex-col gap-1.5">
            <div v-if="i > 0" class="mb-1.5 h-px bg-border" />
            <div class="flex items-center gap-2 text-sm">
              <component :is="KIND_ICON[j.kind]" class="size-3.5 shrink-0 text-primary" aria-hidden="true" />
              <span class="min-w-0 flex-1 truncate">{{ label(j) }}</span>
              <span v-if="progressPercent(j) !== null" class="shrink-0 font-mono text-xs text-muted-foreground tabular-nums">{{ progressPercent(j) }}%</span>
            </div>
            <div
              class="h-1 overflow-hidden rounded-full bg-muted"
              role="progressbar"
              :aria-label="label(j)"
              aria-valuemin="0"
              aria-valuemax="100"
              :aria-valuenow="progressPercent(j) ?? undefined"
            >
              <div
                v-if="progressPercent(j) !== null"
                class="h-full rounded-full bg-primary transition-[width]"
                :style="{ width: `${progressPercent(j)}%` }"
              />
              <div v-else-if="j.status === 'running'" class="h-full w-1/3 animate-pulse rounded-full bg-primary/60" />
            </div>
            <div class="text-xs text-muted-foreground">{{ stage(j) }}</div>
          </div>
        </template>
        <p v-if="list.more" class="text-xs text-muted-foreground">還有 {{ list.more }} 項</p>
      </template>
    </template>
  </div>
</template>
