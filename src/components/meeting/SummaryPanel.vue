<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { Copy, Pencil } from "@lucide/vue";
import { toast } from "vue-sonner";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Progress } from "@/components/ui/progress";
import { Textarea } from "@/components/ui/textarea";
import { formatClockPrecise } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { isActive, stageLabel, STATUS_LABEL } from "@/lib/jobs";
import { SUMMARY_DETAIL_LABEL } from "@/lib/meetings";
import { useJobsStore } from "@/stores/jobs";
import { useModelsStore } from "@/stores/models";
import type { SummaryCitation, SummaryDetailLevel, SummarySection, SummarySectionEdit, SummaryTemplate, SummaryVersion, SummaryView } from "@/types/backend";

const props = defineProps<{ meetingId: string; versionId: string; title: string; date: string; hasAudio: boolean }>();
const emit = defineEmits<{ seek: [citation: SummaryCitation]; clearCitation: [] }>();
const jobs = useJobsStore();
const models = useModelsStore();
const summary = ref<SummaryView | null>(null);
const versions = ref<SummaryVersion[]>([]);
const selectedVersion = ref("");
const modelId = ref("");
const templates = ref<SummaryTemplate[]>([]);
const templateId = ref("");
const detailLevel = ref<SummaryDetailLevel>("standard");
const loading = ref(true);
const starting = ref(false);
const error = ref<string | null>(null);
const editing = ref<(SummarySectionEdit & { title: string }) | null>(null);
const saving = ref(false);
const editError = ref<string | null>(null);
const templateError = ref<string | null>(null);

const installed = computed(() => models.summaryModels);
watch(installed, (list) => {
  if (!list.some((model) => model.id === modelId.value)) {
    modelId.value = models.defaultSummaryId;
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
    const [result, history] = await Promise.all([
      ipc.summaryGet(props.meetingId, selectedVersion.value || undefined),
      ipc.summaryVersions(props.meetingId),
    ]);
    if (attempt === loadAttempt) {
      summary.value = result;
      versions.value = history;
    }
  } catch (e) {
    if (attempt === loadAttempt) error.value = e instanceof IpcError ? e.message : "無法讀取摘要";
  } finally {
    if (attempt === loadAttempt) loading.value = false;
  }
}

onMounted(() => {
  void models.refresh();
  void load();
  void ipc.templatesList().then((list) => {
    templates.value = list;
    templateId.value = (list.find((item) => item.isDefault) ?? list[0])?.id ?? "";
  }).catch((e) => {
    templateError.value = e instanceof IpcError ? e.message : "無法讀取摘要範本";
  });
});
watch(templateId, (id) => {
  const template = templates.value.find((item) => item.id === id);
  if (template) detailLevel.value = template.detailLevel;
});
watch(() => [job.value?.id, job.value?.status], () => {
  if (job.value?.status === "succeeded") void load();
});
watch(() => props.versionId, () => void load());
watch(() => summary.value?.id, () => emit("clearCitation"));
watch(selectedVersion, () => {
  loading.value = true;
  summary.value = null;
  void load();
});

async function generate() {
  if (!modelId.value || !templateId.value || active.value || starting.value) return;
  starting.value = true;
  error.value = null;
  try {
    await ipc.summaryGenerate({
      meetingId: props.meetingId, versionId: props.versionId, modelId: modelId.value,
      detailLevel: detailLevel.value, templateId: templateId.value || undefined,
    });
    selectedVersion.value = "";
    await jobs.refresh();
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法啟動摘要作業";
  } finally {
    starting.value = false;
  }
}

function sectionText(section: SummarySection) {
  return section.editedText ?? section.items.map((item) => item.text).join("\n");
}

async function copy(section?: SummarySection) {
  const current = summary.value;
  if (!current) return;
  const text = section
    ? `${section.title}\n${sectionText(section)}`
    : [`${props.title} · ${props.date}`, ...current.sections.map((item) => `${item.title}\n${sectionText(item)}`)].join("\n\n");
  try {
    await navigator.clipboard.writeText(text);
    toast.success(section ? "已複製區塊" : "已複製摘要");
  } catch {
    toast.error("無法寫入剪貼簿");
  }
}

function editSection(section: SummarySection) {
  if (!summary.value?.isCurrent) return;
  const text = sectionText(section);
  editError.value = null;
  editing.value = {
    meetingId: props.meetingId, summaryId: summary.value.id, sectionKey: section.key,
    expectedText: text, text, title: section.title,
  };
}

async function saveEdit() {
  const draft = editing.value;
  if (!draft || saving.value) return;
  saving.value = true;
  editError.value = null;
  try {
    await ipc.summarySectionEdit({
      meetingId: draft.meetingId, summaryId: draft.summaryId, sectionKey: draft.sectionKey,
      expectedText: draft.expectedText, text: draft.text,
    });
    editing.value = null;
    emit("clearCitation");
    await load();
  } catch (e) {
    editError.value = e instanceof IpcError ? e.message : "無法儲存摘要區塊";
  } finally {
    saving.value = false;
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
        <label v-if="templates.length" class="flex flex-col gap-1 text-xs text-muted-foreground">
          摘要範本
          <select v-model="templateId" :disabled="active || starting" class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground">
            <option v-for="template in templates" :key="template.id" :value="template.id">{{ template.name }}</option>
          </select>
        </label>
        <label v-if="installed.length" class="flex flex-col gap-1 text-xs text-muted-foreground">
          詳細程度
          <select v-model="detailLevel" :disabled="active || starting" class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground">
            <option v-for="(label, level) in SUMMARY_DETAIL_LABEL" :key="level" :value="level">{{ label }}</option>
          </select>
        </label>
        <Button v-if="installed.length" size="sm" :disabled="active || starting || models.loading || !templateId" @click="generate">
          {{ summary ? "重新產生摘要" : "產生摘要" }}
        </Button>
        <Button v-if="job && active" size="sm" variant="outline" @click="jobs.cancel(job)">取消</Button>
        <template v-if="!installed.length && !models.loading">
          <p class="text-sm text-muted-foreground">{{ models.loadError ?? "請啟動 Ollama，並在模型管理確認本機已有摘要模型。" }}</p>
          <Button variant="outline" size="sm" @click="models.refresh()">重新檢查</Button>
        </template>
      </div>
      <p v-if="templateError" class="text-sm text-destructive" role="alert">{{ templateError }}</p>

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
      <div v-if="versions.length" class="flex flex-wrap items-end gap-3">
        <label class="flex flex-col gap-1 text-xs text-muted-foreground">
          摘要版本
          <select v-model="selectedVersion" class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground">
            <option v-for="version in versions" :key="version.id" :value="version.isCurrent ? '' : version.id">
              第 {{ version.versionNo }} 版{{ version.isCurrent ? "（目前）" : "" }}{{ version.isEdited ? " · 已編輯" : "" }}
            </option>
          </select>
        </label>
        <Button v-if="summary" size="sm" variant="outline" @click="copy()"><Copy class="size-4" aria-hidden="true" />複製全部</Button>
      </div>
      <template v-if="summary">
        <header class="flex flex-col gap-1 border-b border-border pb-3">
          <p class="text-sm font-medium">{{ title }} · {{ date }}</p>
          <p class="text-xs text-muted-foreground">
            摘要第 {{ summary.versionNo }} 版 · {{ summary.templateName }} · {{ summary.modelName }} · {{ SUMMARY_DETAIL_LABEL[summary.detailLevel] }}
            <span v-if="summary.transcriptVersionNo !== null"> · 來源逐字稿第 {{ summary.transcriptVersionNo }} 版</span>
            · {{ new Date(summary.createdAt).toLocaleString("zh-TW") }} · 分 {{ summary.stats.chunks }} 批處理
          </p>
          <p v-if="summary.stale" class="text-xs text-warning" role="status">來源逐字稿已變更，摘要可能需要更新。</p>
          <p v-if="summary.stats.discardedReferences || summary.stats.discardedItems" class="text-xs text-warning">
            已略過 {{ summary.stats.discardedReferences }} 筆無效引用與 {{ summary.stats.discardedItems }} 則缺少有效引用的內容。
          </p>
        </header>
        <section v-for="section in summary.sections" :key="section.key" class="flex flex-col gap-2">
          <div class="flex flex-wrap items-center gap-2">
            <h3 class="mr-auto text-sm font-semibold">{{ section.title }}</h3>
            <span v-if="section.editedText !== undefined" class="text-xs text-muted-foreground">已人工編輯</span>
            <Button v-if="summary.isCurrent" size="sm" variant="ghost" :aria-label="`編輯${section.title}`" @click="editSection(section)"><Pencil class="size-4" aria-hidden="true" />編輯</Button>
            <Button size="sm" variant="ghost" :aria-label="`複製${section.title}`" @click="copy(section)"><Copy class="size-4" aria-hidden="true" />複製</Button>
          </div>
          <p v-if="section.editedText !== undefined" class="selectable whitespace-pre-wrap text-sm leading-relaxed">{{ section.editedText }}</p>
          <ul v-else class="list-disc space-y-2 pl-5 text-sm">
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
  <Dialog :open="editing !== null" @update:open="(open) => { if (!open && !saving) editing = null; }">
    <DialogContent v-if="editing" class="sm:max-w-lg">
      <DialogHeader>
        <DialogTitle>編輯{{ editing.title }}</DialogTitle>
        <DialogDescription>這個區塊會以你輸入的純文字呈現。</DialogDescription>
      </DialogHeader>
      <Textarea v-model="editing.text" :aria-label="editing.title" :disabled="saving" class="min-h-40 max-h-[50vh]" />
      <p v-if="editError" class="text-sm text-destructive" role="alert">{{ editError }}</p>
      <DialogFooter>
        <Button variant="outline" :disabled="saving" @click="editing = null">取消</Button>
        <Button :disabled="saving || !editing.text.trim() || editing.text.trim() === editing.expectedText" @click="saveEdit">儲存</Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
