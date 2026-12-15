<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { RouterLink } from "vue-router";
import { ChevronDown, Copy, Pencil } from "@lucide/vue";
import { toast } from "vue-sonner";
import ExternalLink from "@/components/patterns/ExternalLink.vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Label } from "@/components/ui/label";
import { Progress } from "@/components/ui/progress";
import { Textarea } from "@/components/ui/textarea";
import { formatClockPrecise } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { isActive, stageLabel, STATUS_LABEL } from "@/lib/jobs";
import { SUMMARY_DETAIL_LABEL } from "@/lib/meetings";
import { displaySpeakerNames, editedSpeakerNamesChanged, sectionSpeakerIds, sectionSpeakerLabel, sectionText, sourceSpeakerLabel } from "@/lib/summaries";
import { speakerName } from "@/lib/transcript";
import { useJobsStore } from "@/stores/jobs";
import { useModelsStore } from "@/stores/models";
import type { ChatGptModel, CloudSummaryConfirmation, CloudSummaryModel, CloudSummaryPreview, SummaryRequest, Speaker, SummaryCitation, SummaryDetailLevel, SummarySection, SummarySectionEdit, SummaryTemplate, SummaryVersion, SummaryView } from "@/types/backend";

const props = defineProps<{ meetingId: string; versionId: string; title: string; date: string; hasAudio: boolean; speakers: Speaker[] }>();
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
const editing = ref<(SummarySectionEdit & { title: string; legacySpeakerLabel?: string }) | null>(null);
const saving = ref(false);
const editError = ref<string | null>(null);
const templateError = ref<string | null>(null);
const canSaveEdit = computed(() => {
  const draft = editing.value;
  return !!draft && !saving.value && !!draft.text.trim() && (
    draft.text.trim() !== draft.expectedText || JSON.stringify(draft.speakerIds) !== JSON.stringify(draft.expectedSpeakerIds)
  );
});
const selectedSpeakerLabel = computed(() => {
  const draft = editing.value;
  if (!draft) return "";
  if (draft.speakerIds === null) return draft.legacySpeakerLabel ?? "";
  const names = { ...summary.value?.speakerNames, ...Object.fromEntries(props.speakers.map((speaker) => [speaker.id, speakerName(speaker)])) };
  return displaySpeakerNames(draft.speakerIds, names);
});

const installed = computed(() => models.summaryModels);
const cloudModels = ref<CloudSummaryModel[]>([]);
const cloudModelsError = ref<string | null>(null);
const cloudLoading = ref(true);
const chatgptModels = ref<ChatGptModel[]>([]);
const chatgptModelsError = ref<string | null>(null);
const chatgptLoading = ref(true);
const hasModels = computed(() => installed.value.length > 0 || cloudModels.value.length > 0 || chatgptModels.value.length > 0);
const usesChatGpt = computed(() => chatgptModels.value.some((model) => model.id === modelId.value));
const usesCloud = computed(() => usesChatGpt.value || cloudModels.value.some((model) => model.id === modelId.value));
watch([installed, cloudModels, chatgptModels], ([local, cloud, chatgpt]) => {
  if (![...local, ...cloud, ...chatgpt].some((model) => model.id === modelId.value)) {
    modelId.value = models.defaultSummaryId || cloud[0]?.id || chatgpt[0]?.id || "";
  }
}, { immediate: true });

async function loadChatGptModels() {
  chatgptLoading.value = true;
  chatgptModelsError.value = null;
  try {
    chatgptModels.value = await ipc.chatgptModels();
  } catch (e) {
    chatgptModelsError.value = e instanceof IpcError ? e.message : "無法讀取 ChatGPT 方案模型";
  } finally {
    chatgptLoading.value = false;
  }
}

async function loadCloudModels() {
  cloudLoading.value = true;
  cloudModelsError.value = null;
  try {
    cloudModels.value = await ipc.cloudModelsList();
  } catch (e) {
    cloudModelsError.value = e instanceof IpcError ? e.message : "無法讀取雲端模型";
  } finally {
    cloudLoading.value = false;
  }
}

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
  void loadCloudModels();
  void loadChatGptModels();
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

const pendingCloud = ref<SummaryRequest | null>(null);
const anonymize = ref(true);
const cloudPreview = ref<CloudSummaryPreview | null>(null);
const previewError = ref<string | null>(null);
const previewUsageLimit = ref(false);
let previewAttempt = 0;

async function loadCloudPreview() {
  const request = pendingCloud.value;
  if (!request) return;
  const attempt = ++previewAttempt;
  cloudPreview.value = null;
  previewError.value = null;
  previewUsageLimit.value = false;
  try {
    const result = await ipc.summaryCloudPreview(request, anonymize.value);
    if (attempt === previewAttempt) cloudPreview.value = result;
  } catch (e) {
    if (attempt === previewAttempt) {
      previewError.value = e instanceof IpcError ? e.message : "無法預覽會傳送的內容";
      previewUsageLimit.value = e instanceof IpcError && e.code === "CHATGPT_USAGE_LIMIT";
    }
  }
}

function closeCloudPreview() {
  if (starting.value) return;
  previewAttempt++;
  pendingCloud.value = null;
  cloudPreview.value = null;
  previewError.value = null;
}

watch(anonymize, () => void loadCloudPreview());
watch(() => [props.meetingId, props.versionId], closeCloudPreview);

async function queue(request: SummaryRequest, confirmation?: CloudSummaryConfirmation) {
  if (active.value || starting.value) return;
  starting.value = true;
  error.value = null;
  try {
    await ipc.summaryGenerate(request, confirmation);
    pendingCloud.value = null;
    selectedVersion.value = "";
    await jobs.refresh();
  } catch (e) {
    const message = e instanceof IpcError ? e.message : "無法啟動摘要作業";
    if (confirmation && pendingCloud.value) {
      cloudPreview.value = null;
      previewError.value = message;
      previewUsageLimit.value = e instanceof IpcError && e.code === "CHATGPT_USAGE_LIMIT";
    } else {
      error.value = message;
    }
  } finally {
    starting.value = false;
  }
}

async function generate() {
  if (!modelId.value || !templateId.value || active.value || starting.value || pendingCloud.value) return;
  const request = {
    meetingId: props.meetingId, versionId: props.versionId, modelId: modelId.value,
    detailLevel: detailLevel.value, templateId: templateId.value,
  };
  if (usesCloud.value) {
    error.value = null;
    pendingCloud.value = request;
    await loadCloudPreview();
    return;
  }
  await queue(request);
}

function sendCloud() {
  if (pendingCloud.value && cloudPreview.value?.confirmation.anonymizeSpeakers === anonymize.value) {
    void queue(pendingCloud.value, cloudPreview.value.confirmation);
  }
}

async function copy(section?: SummarySection) {
  const current = summary.value;
  if (!current) return;
  const text = section
    ? `${section.title}\n${sectionText(section, current.speakerNames)}`
    : [`${props.title} · ${props.date}`, ...current.sections.map((item) => `${item.title}\n${sectionText(item, current.speakerNames)}`)].join("\n\n");
  try {
    await navigator.clipboard.writeText(text);
    toast.success(section ? "已複製區塊" : "已複製摘要");
  } catch {
    toast.error("無法寫入剪貼簿");
  }
}

function editSection(section: SummarySection) {
  if (!summary.value?.isCurrent) return;
  const text = section.editedText ?? section.items.map((item) => item.text).join("\n");
  const speakerIds = sectionSpeakerIds(section);
  editError.value = null;
  editing.value = {
    meetingId: props.meetingId, summaryId: summary.value.id, sectionKey: section.key,
    expectedText: text, expectedSpeakerIds: speakerIds, text, speakerIds,
    title: section.title, legacySpeakerLabel: section.editedSpeakerLabel,
  };
}

function selectSpeaker(id: string, checked: boolean) {
  const draft = editing.value;
  if (!draft) return;
  const ids = new Set(draft.speakerIds ?? []);
  if (checked) ids.add(id);
  else ids.delete(id);
  draft.speakerIds = props.speakers.filter((speaker) => ids.has(speaker.id)).map((speaker) => speaker.id);
}

async function saveEdit() {
  const draft = editing.value;
  if (!draft || !canSaveEdit.value) return;
  saving.value = true;
  editError.value = null;
  try {
    await ipc.summarySectionEdit({
      meetingId: draft.meetingId, summaryId: draft.summaryId, sectionKey: draft.sectionKey,
      expectedText: draft.expectedText, expectedSpeakerIds: draft.expectedSpeakerIds,
      text: draft.text, speakerIds: draft.speakerIds,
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
        <label v-if="hasModels" class="flex flex-col gap-1 text-xs text-muted-foreground">
          摘要模型
          <select v-model="modelId" :disabled="active || starting" class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground">
            <optgroup v-if="installed.length" label="本機 Ollama">
              <option v-for="model in installed" :key="model.id" :value="model.id">{{ model.name }}</option>
            </optgroup>
            <optgroup v-if="cloudModels.length" label="雲端">
              <option v-for="model in cloudModels" :key="model.id" :value="model.id">{{ model.name }}（雲端）</option>
            </optgroup>
            <optgroup v-if="chatgptModels.length" label="ChatGPT 方案（實驗功能）">
              <option v-for="model in chatgptModels" :key="model.id" :value="model.id">{{ model.name }}</option>
            </optgroup>
          </select>
        </label>
        <label v-if="templates.length" class="flex flex-col gap-1 text-xs text-muted-foreground">
          摘要範本
          <select v-model="templateId" :disabled="active || starting" class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground">
            <option v-for="template in templates" :key="template.id" :value="template.id">{{ template.name }}</option>
          </select>
        </label>
        <label v-if="hasModels" class="flex flex-col gap-1 text-xs text-muted-foreground">
          詳細程度
          <select v-model="detailLevel" :disabled="active || starting" class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground">
            <option v-for="(label, level) in SUMMARY_DETAIL_LABEL" :key="level" :value="level">{{ label }}</option>
          </select>
        </label>
        <Button v-if="hasModels" size="sm" :disabled="active || starting || !modelId || !templateId" @click="generate">
          {{ summary ? "重新產生摘要" : "產生摘要" }}
        </Button>
        <Button v-if="job && active" size="sm" variant="outline" @click="jobs.cancel(job)">取消</Button>
        <template v-if="!hasModels && !models.loading && !cloudLoading && !chatgptLoading">
          <p class="text-sm text-muted-foreground">請在 <RouterLink :to="{ name: 'models' }" class="underline underline-offset-2">模型管理</RouterLink> 設定摘要模型。</p>
          <Button variant="outline" size="sm" @click="() => { void models.refresh(); void loadCloudModels(); void loadChatGptModels(); }">重新檢查</Button>
        </template>
      </div>
      <p v-if="usesChatGpt" class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        <span>使用 ChatGPT 方案</span><ExternalLink href="https://chatgpt.com/settings/usage">管理用量</ExternalLink>
      </p>
      <p v-if="chatgptModelsError" class="text-sm text-destructive" role="alert">
        {{ chatgptModelsError }}
        <RouterLink :to="{ name: 'models', hash: '#chatgpt-plan' }" class="underline underline-offset-2">管理 ChatGPT 帳號</RouterLink>
      </p>
      <p v-if="cloudModelsError" class="text-sm text-destructive" role="alert">{{ cloudModelsError }}</p>
      <p v-if="templateError" class="text-sm text-destructive" role="alert">{{ templateError }}</p>

      <div v-if="job && (active || job.status !== 'succeeded')" class="flex flex-col gap-2 text-sm" :role="job.status === 'failed' ? 'alert' : 'status'">
        <p :class="job.status === 'failed' ? 'text-destructive' : 'text-muted-foreground'">
          {{ STATUS_LABEL[job.status] }}
          <span v-if="active && stageLabel(job.stage)"> · {{ stageLabel(job.stage) }}</span>
          <span v-if="job.status === 'failed' && job.errorMessage"> · {{ job.errorMessage }}</span>
        </p>
        <div v-if="job.errorCode === 'CHATGPT_USAGE_LIMIT'" class="flex flex-wrap gap-3">
          <ExternalLink href="https://chatgpt.com/settings/usage" class="font-medium">管理用量</ExternalLink>
          <RouterLink :to="{ name: 'models', hash: '#chatgpt-plan' }" class="text-muted-foreground underline underline-offset-2">管理 ChatGPT 帳號</RouterLink>
        </div>
        <Progress v-if="active && job.progress !== null" :model-value="job.progress * 100" class="h-1.5" aria-label="摘要生成進度" />
      </div>
      <Dialog :open="pendingCloud !== null" @update:open="(open) => { if (!open) closeCloudPreview(); }">
        <DialogContent v-if="pendingCloud">
          <DialogHeader>
            <DialogTitle>傳送逐字稿以產生摘要？</DialogTitle>
            <DialogDescription>將送出逐字稿文字、講者名稱或代號與摘要範本。音訊留在本機。</DialogDescription>
          </DialogHeader>
          <dl v-if="cloudPreview" class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm">
            <dt class="text-muted-foreground">服務</dt><dd>{{ cloudPreview.service }}</dd>
            <template v-if="cloudPreview.accountLabel">
              <dt class="text-muted-foreground">ChatGPT 帳號</dt><dd class="break-all">{{ cloudPreview.accountLabel }}</dd>
            </template>
            <dt class="text-muted-foreground">端點網址</dt><dd class="break-all">{{ cloudPreview.endpoint }}</dd>
            <dt class="text-muted-foreground">預估送出字數</dt><dd>約 {{ cloudPreview.estimatedChars.toLocaleString("zh-TW") }} 字（含提示與範本）</dd>
          </dl>
          <p v-else-if="previewError" class="text-sm text-destructive" role="alert">{{ previewError }}</p>
          <p v-else class="text-sm text-muted-foreground" role="status">正在估算會送出的字數…</p>
          <label class="flex items-center gap-2 text-sm">
            <input v-model="anonymize" type="checkbox" class="accent-primary" :disabled="starting" />
            將講者名稱換成代號
          </label>
          <DialogFooter>
            <Button variant="outline" :disabled="starting" @click="closeCloudPreview">取消</Button>
            <ExternalLink v-if="previewUsageLimit" href="https://chatgpt.com/settings/usage" class="text-sm font-medium">管理用量</ExternalLink>
            <Button v-else-if="previewError" @click="loadCloudPreview">重新讀取</Button>
            <Button v-else :disabled="!cloudPreview || starting || active" @click="sendCloud">傳送</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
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
            <span v-if="summary.cloudService"> · 由 {{ summary.cloudService }} 產生（雲端）</span>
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
          <template v-if="section.editedText !== undefined">
            <p class="selectable whitespace-pre-wrap text-sm leading-relaxed">{{ section.editedText }}</p>
            <p v-if="sectionSpeakerLabel(section, summary.speakerNames)" class="selectable text-xs text-muted-foreground">
              來源講者：{{ sectionSpeakerLabel(section, summary.speakerNames) }}
            </p>
            <p v-if="editedSpeakerNamesChanged(section, summary.speakerNames)" class="text-xs text-warning" role="status">
              來源講者的名稱已變更，請檢查這段人工編輯的文字。
            </p>
          </template>
          <ul v-else class="list-disc space-y-2 pl-5 text-sm">
            <li v-for="(item, index) in section.items" :key="index" class="leading-relaxed">
              <span class="selectable whitespace-pre-wrap">{{ item.text }}</span>
              <template v-for="source in item.citations" :key="source.segmentId">
                <Button v-if="hasAudio" size="sm" variant="outline" class="ml-1 h-6 px-1.5 font-mono text-xs" :aria-label="`跳到音訊 ${formatClockPrecise(source.startMs)}`" @click="emit('seek', source)">
                  {{ formatClockPrecise(source.startMs) }}
                </Button>
                <span v-else class="ml-1 font-mono text-xs text-muted-foreground">{{ formatClockPrecise(source.startMs) }}</span>
              </template>
              <span v-if="sourceSpeakerLabel(item, summary.speakerNames)" class="selectable block text-xs text-muted-foreground">
                {{ sourceSpeakerLabel(item, summary.speakerNames) }}
              </span>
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
      <div class="flex flex-col gap-1.5">
        <Label for="summary-edit-text">摘要正文</Label>
        <Textarea id="summary-edit-text" v-model="editing.text" :disabled="saving" class="min-h-40 max-h-[50vh]" />
      </div>
      <div class="flex flex-col gap-1.5">
        <Label for="summary-edit-speakers">來源講者名稱</Label>
        <DropdownMenu :modal="false">
          <DropdownMenuTrigger as-child>
            <Button id="summary-edit-speakers" type="button" variant="outline" class="w-full justify-between" :disabled="saving">
              <span class="min-w-0 truncate" :class="selectedSpeakerLabel ? '' : 'text-muted-foreground'">{{ selectedSpeakerLabel || "選擇逐字稿講者" }}</span>
              <ChevronDown class="size-4 shrink-0" aria-hidden="true" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" class="max-h-64 w-[var(--reka-dropdown-menu-trigger-width)] overflow-y-auto">
            <DropdownMenuCheckboxItem v-for="speaker in speakers" :key="speaker.id"
              :model-value="editing.speakerIds?.includes(speaker.id) ?? false"
              @select.prevent @update:model-value="selectSpeaker(speaker.id, $event === true)">
              {{ speakerName(speaker) }}
            </DropdownMenuCheckboxItem>
            <DropdownMenuItem v-if="!speakers.length" disabled>逐字稿目前沒有講者</DropdownMenuItem>
            <template v-if="selectedSpeakerLabel || editing.speakerIds?.length">
              <DropdownMenuSeparator />
              <DropdownMenuItem @select="editing.speakerIds = []">清除選取</DropdownMenuItem>
            </template>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      <p v-if="editError" class="text-sm text-destructive" role="alert">{{ editError }}</p>
      <DialogFooter>
        <Button variant="outline" :disabled="saving" @click="editing = null">取消</Button>
        <Button :disabled="!canSaveEdit" @click="saveEdit">儲存</Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
