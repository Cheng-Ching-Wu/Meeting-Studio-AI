<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { formatClockPrecise } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { isActive, stageLabel, STATUS_LABEL } from "@/lib/jobs";
import { useJobsStore } from "@/stores/jobs";
import { useModelsStore } from "@/stores/models";
import type { SummaryCitation, SummaryView } from "@/types/backend";

const props = defineProps<{ meetingId: string; versionId: string; title: string; date: string; hasAudio: boolean }>();
const emit = defineEmits<{ seek: [citation: SummaryCitation] }>();
const jobs = useJobsStore();
const models = useModelsStore();
const summary = ref<SummaryView | null>(null);
const modelId = ref("");
const loading = ref(true);
const starting = ref(false);
const error = ref<string | null>(null);

const installed = computed(() => models.models.filter((model) =>
  model.kind === "summary" && model.provider === "ollama" && model.status === "ready",
));
watch(installed, (list) => {
  if (!list.some((model) => model.id === modelId.value)) {
    modelId.value = (list.find((model) => model.isDefault) ?? list[0])?.id ?? "";
  }
}, { immediate: true });

const meetingJobs = computed(() => jobs.jobs.filter((job) => job.meetingId === props.meetingId && job.kind === "summarize"));
const job = computed(() => meetingJobs.value.find(isActive)
  ?? [...meetingJobs.value].sort((a, b) => b.createdAt.localeCompare(a.createdAt))[0]);
const active = computed(() => job.value ? isActive(job.value) : false);

let loadAttempt = 0;
async function load() {
  const attempt = ++loadAttempt;
  error.value = null;
  try {
    const result = await ipc.summaryGet(props.meetingId);
    if (attempt === loadAttempt) summary.value = result;
  } catch (e) {
    if (attempt === loadAttempt) error.value = e instanceof IpcError ? e.message : "無法讀取摘要";
  } finally {
    if (attempt === loadAttempt) loading.value = false;
  }
}

onMounted(() => {
  void models.refresh();
  void load();
});
watch(() => [job.value?.id, job.value?.status], () => {
  if (job.value?.status === "succeeded") void load();
});
watch(() => props.versionId, () => void load());

async function generate() {
  if (!modelId.value || active.value || starting.value) return;
  starting.value = true;
  error.value = null;
  try {
    await ipc.summaryGenerate({ meetingId: props.meetingId, versionId: props.versionId, modelId: modelId.value });
    await jobs.refresh();
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法啟動摘要作業";
  } finally {
    starting.value = false;
  }
}
</script>

<template>
  <section class="min-h-0 flex-1 overflow-y-auto" aria-label="會議摘要">
    <div class="mx-auto flex max-w-5xl flex-col gap-5 px-8 py-5">
      <div class="flex flex-wrap items-end gap-3">
        <label v-if="installed.length" class="flex flex-col gap-1 text-xs text-muted-foreground">
          摘要模型
          <select v-model="modelId" :disabled="active || starting" class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground">
            <option v-for="model in installed" :key="model.id" :value="model.id">{{ model.name }}</option>
          </select>
        </label>
        <Button v-if="installed.length" size="sm" :disabled="active || starting || models.loading" @click="generate">
          {{ summary ? "重新產生摘要" : "產生摘要" }}
        </Button>
        <Button v-if="job && active" size="sm" variant="outline" @click="jobs.cancel(job)">取消</Button>
        <template v-if="!installed.length && !models.loading">
          <p class="text-sm text-muted-foreground">{{ models.loadError ?? "請啟動 Ollama，並在模型管理確認本機已有摘要模型。" }}</p>
          <Button variant="outline" size="sm" @click="models.refresh()">重新檢查</Button>
        </template>
      </div>

      <div v-if="job && (active || job.status !== 'succeeded')" class="flex flex-col gap-2 text-sm" :role="job.status === 'failed' ? 'alert' : 'status'">
        <p :class="job.status === 'failed' ? 'text-destructive' : 'text-muted-foreground'">
          {{ STATUS_LABEL[job.status] }}
          <span v-if="active && stageLabel(job.stage)"> · {{ stageLabel(job.stage) }}</span>
          <span v-if="job.status === 'failed' && job.errorMessage"> · {{ job.errorMessage }}</span>
        </p>
        <Progress v-if="active && job.progress !== null" :model-value="job.progress * 100" class="h-1.5" aria-label="摘要生成進度" />
      </div>
      <p v-if="error" class="text-sm text-destructive" role="alert">{{ error }}</p>
      <p v-else-if="loading" class="text-sm text-muted-foreground" role="status">正在讀取摘要…</p>
      <template v-if="summary">
        <header class="flex flex-col gap-1 border-b border-border pb-3">
          <p class="text-sm font-medium">{{ title }} · {{ date }}</p>
          <p class="text-xs text-muted-foreground">
            摘要第 {{ summary.versionNo }} 版 · {{ summary.modelName }}
            <span v-if="summary.transcriptVersionNo !== null"> · 來源逐字稿第 {{ summary.transcriptVersionNo }} 版</span>
            · {{ new Date(summary.createdAt).toLocaleString("zh-TW") }} · 分 {{ summary.stats.chunks }} 批處理
          </p>
          <p v-if="summary.stale" class="text-xs text-warning" role="status">來源逐字稿已變更，摘要可能需要更新。</p>
          <p v-if="summary.stats.discardedReferences || summary.stats.discardedItems" class="text-xs text-warning">
            已略過 {{ summary.stats.discardedReferences }} 筆無效引用與 {{ summary.stats.discardedItems }} 則缺少有效引用的內容。
          </p>
        </header>
        <section v-for="section in summary.sections" :key="section.key" class="flex flex-col gap-2">
          <h3 class="text-sm font-semibold">{{ section.title }}</h3>
          <ul class="list-disc space-y-2 pl-5 text-sm">
            <li v-for="(item, index) in section.items" :key="index" class="leading-relaxed">
              <span class="selectable whitespace-pre-wrap">{{ item.text }}</span>
              <template v-for="source in item.citations" :key="source.segmentId">
                <Button v-if="hasAudio" size="sm" variant="outline" class="ml-1 h-6 px-1.5 font-mono text-xs" :aria-label="`跳到音訊 ${formatClockPrecise(source.startMs)}`" @click="emit('seek', source)">
                  {{ formatClockPrecise(source.startMs) }}
                </Button>
                <span v-else class="ml-1 font-mono text-xs text-muted-foreground">{{ formatClockPrecise(source.startMs) }}</span>
              </template>
            </li>
          </ul>
        </section>
      </template>
    </div>
  </section>
</template>
