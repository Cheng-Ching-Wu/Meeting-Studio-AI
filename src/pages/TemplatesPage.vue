<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { ArrowDown, ArrowUp, Copy, GripVertical, Plus, Trash2 } from "@lucide/vue";
import { open, save } from "@tauri-apps/plugin-dialog";
import { toast } from "vue-sonner";
import PageHeader from "@/components/patterns/PageHeader.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { ipc, IpcError } from "@/lib/ipc";
import { isActive, stageLabel, STATUS_LABEL } from "@/lib/jobs";
import { SUMMARY_DETAIL_LABEL } from "@/lib/meetings";
import { sourceSpeakerLabel } from "@/lib/summaries";
import { useJobsStore } from "@/stores/jobs";
import { useModelsStore } from "@/stores/models";
import type { MeetingSummary, SummaryPreview, SummaryTemplate, SummaryTemplateInput } from "@/types/backend";

const models = useModelsStore();
const jobs = useJobsStore();
const templates = ref<SummaryTemplate[]>([]);
const selectedId = ref("");
const selected = computed(() => templates.value.find((item) => item.id === selectedId.value));
const draft = ref<SummaryTemplateInput | null>(null);
const draftId = ref<string | undefined>();
const dragging = ref<number | null>(null);
const dragTarget = ref<number | null>(null);
const loading = ref(true);
const busy = ref(false);
const error = ref<string | null>(null);
const pendingDelete = ref<SummaryTemplate | null>(null);

function asInput(template: SummaryTemplateInput): SummaryTemplateInput {
  return {
    name: template.name,
    description: template.description,
    detailLevel: template.detailLevel,
    sections: template.sections.map((section) => ({ ...section })),
  };
}

async function load(preferred = selectedId.value) {
  try {
    const list = await ipc.templatesList();
    templates.value = list;
    selectedId.value = list.some((item) => item.id === preferred) ? preferred : list[0]?.id ?? "";
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法讀取摘要範本";
  } finally {
    loading.value = false;
  }
}

function addSection() {
  if (!draft.value || draft.value.sections.length >= 12) return;
  const key = `section_${crypto.randomUUID().slice(0, 8)}`;
  draft.value.sections.push({ key, title: "", instruction: "" });
}

function openDraft(template?: SummaryTemplate, duplicate = false) {
  error.value = null;
  draftId.value = duplicate ? undefined : template?.id;
  draft.value = template ? asInput(template) : { name: "", description: "", detailLevel: "standard", sections: [] };
  if (duplicate && template) draft.value.name = `${Array.from(template.name).slice(0, 77).join("")} 複本`;
  if (!draft.value.sections.length) addSection();
}

function moveSection(from: number, to: number) {
  const sections = draft.value?.sections;
  if (!sections || from === to || !sections[from] || !sections[to]) return;
  const [section] = sections.splice(from, 1);
  if (section) sections.splice(to, 0, section);
}

function startDrag(index: number, event: PointerEvent) {
  if (!event.isPrimary || event.button !== 0 || !(event.currentTarget instanceof HTMLElement)) return;
  // Tauri's native file drop owns HTML drag events on Windows.
  event.preventDefault();
  event.currentTarget.setPointerCapture(event.pointerId);
  dragging.value = index;
  dragTarget.value = index;
}

function targetSection(event: PointerEvent) {
  if (dragging.value === null) return;
  const row = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("[data-template-section]");
  dragTarget.value = row ? Number(row.dataset.templateSection) : null;
}

function cancelDrag() {
  dragging.value = null;
  dragTarget.value = null;
}

function dropSection(event: PointerEvent) {
  targetSection(event);
  if (dragging.value !== null && dragTarget.value !== null) moveSection(dragging.value, dragTarget.value);
  cancelDrag();
}

async function action(fallback: string, fn: () => Promise<void>) {
  if (busy.value) return;
  busy.value = true;
  error.value = null;
  try {
    await fn();
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : fallback;
  } finally {
    busy.value = false;
  }
}

function saveDraft() {
  const input = draft.value;
  if (!input) return;
  void action("無法儲存摘要範本", async () => {
    const saved = await ipc.templateSave(asInput(input), draftId.value);
    draft.value = null;
    await load(saved.id);
    toast.success("已儲存範本");
  });
}

function deleteSelected() {
  const template = pendingDelete.value;
  if (!template) return;
  void action("無法刪除摘要範本", async () => {
    await ipc.templateDelete(template.id);
    pendingDelete.value = null;
    await load();
    toast.success("已刪除範本");
  });
}

const filters = [{ name: "JSON", extensions: ["json"] }];

function importTemplate() {
  void action("無法匯入摘要範本", async () => {
    const path = await open({ title: "匯入摘要範本", multiple: false, filters });
    if (typeof path !== "string") return;
    const result = await ipc.templateImport(path);
    await load(result.id);
    toast.success("已匯入自訂範本");
  });
}

function exportTemplate(template: SummaryTemplate) {
  void action("無法匯出摘要範本", async () => {
    const path = await save({ title: "匯出摘要範本", defaultPath: "摘要範本.json", filters });
    if (!path) return;
    await ipc.templateExport(template.id, path);
    toast.success("已匯出範本");
  });
}

function setDefault(template: SummaryTemplate) {
  void action("無法設定預設範本", async () => {
    await ipc.templateSetDefault(template.id);
    await load(template.id);
  });
}

const meetings = ref<MeetingSummary[]>([]);
const previewMeeting = ref("");
const previewModel = ref("");
const previewJobId = ref("");
const previewTitle = ref("");
const preview = ref<SummaryPreview | null>(null);
const previewError = ref<string | null>(null);
const previewStarting = ref(false);
const previewJob = computed(() => jobs.jobs.find((job) => job.id === previewJobId.value));
const previewActive = computed(() => previewJob.value ? isActive(previewJob.value) : false);
const previewInput = computed(() => draft.value ?? selected.value);

onMounted(() => {
  void load();
  void models.refresh();
  void ipc.meetingsList(200).then((list) => {
    meetings.value = list.filter((meeting) => meeting.transcriptStatus === "done");
  }).catch((e) => {
    previewError.value = e instanceof IpcError ? e.message : "無法載入可供預覽的會議";
  });
});
watch(() => models.summaryModels, (list) => {
  if (!list.some((item) => item.id === previewModel.value)) previewModel.value = models.defaultSummaryId;
}, { immediate: true });
watch(() => [previewJobId.value, previewJob.value?.status] as const, async ([id, status]) => {
  if (status !== "succeeded" || !id) return;
  try {
    const result = await ipc.templatePreviewGet(id);
    if (id === previewJobId.value) preview.value = result;
  } catch (e) {
    if (id === previewJobId.value) previewError.value = e instanceof IpcError ? e.message : "無法讀取預覽";
  }
});

async function runPreview() {
  const input = previewInput.value;
  if (!input || !previewModel.value || previewStarting.value || previewActive.value) return;
  previewStarting.value = true;
  preview.value = null;
  previewError.value = null;
  previewTitle.value = input.name;
  try {
    const job = await ipc.templatePreview({ input: asInput(input), modelId: previewModel.value, meetingId: previewMeeting.value || undefined });
    previewJobId.value = job.id;
    await jobs.refresh();
  } catch (e) {
    previewError.value = e instanceof IpcError ? e.message : "無法啟動預覽";
  } finally {
    previewStarting.value = false;
  }
}
</script>

<template>
  <div>
    <PageHeader title="摘要範本" description="設定 Ollama 生成摘要時使用的區塊與指令。">
      <template #actions>
        <Button variant="outline" size="sm" :disabled="busy || !!draft" @click="importTemplate">匯入 JSON</Button>
        <Button size="sm" :disabled="busy || !!draft" @click="openDraft()"><Plus class="size-4" aria-hidden="true" />新增範本</Button>
      </template>
    </PageHeader>

    <div class="grid gap-5 px-8 py-6 md:grid-cols-[15rem_minmax(0,1fr)]">
      <nav class="flex flex-col gap-1" aria-label="摘要範本清單">
        <p v-if="loading" class="text-sm text-muted-foreground" role="status">正在讀取範本…</p>
        <Button v-for="template in templates" :key="template.id" :variant="template.id === selectedId ? 'secondary' : 'ghost'"
          class="justify-start" :aria-pressed="template.id === selectedId" :disabled="busy || !!draft"
          @click="selectedId = template.id; preview = null">
          <span class="min-w-0 flex-1 truncate text-left">{{ template.name }}</span>
          <Badge v-if="template.isDefault" variant="outline">預設</Badge>
        </Button>
      </nav>

      <div class="flex min-w-0 flex-col gap-5">
        <p v-if="error" class="text-sm text-destructive" role="alert">{{ error }}</p>
        <form v-if="draft" class="flex flex-col gap-4 rounded-lg border border-border bg-card p-4" @submit.prevent="saveDraft">
          <div class="grid gap-3 sm:grid-cols-[minmax(0,1fr)_9rem]">
            <div class="flex flex-col gap-1.5">
              <Label for="summary-template-name">範本名稱</Label>
              <Input id="summary-template-name" v-model="draft.name" maxlength="80" required />
            </div>
            <label class="flex flex-col gap-1.5 text-sm font-medium">
              詳細程度
              <select v-model="draft.detailLevel" class="h-9 rounded-md border border-input bg-background px-2 text-sm">
                <option v-for="(label, level) in SUMMARY_DETAIL_LABEL" :key="level" :value="level">{{ label }}</option>
              </select>
            </label>
          </div>
          <div class="flex flex-col gap-1.5">
            <Label for="summary-template-description">描述</Label>
            <Textarea id="summary-template-description" v-model="draft.description" maxlength="400" />
          </div>

          <ol class="space-y-3" aria-label="生成區塊">
            <li v-for="(section, index) in draft.sections" :key="section.key" :data-template-section="index" class="flex flex-col gap-2 rounded-md border border-border p-3"
              :class="dragging === index ? 'opacity-60' : dragTarget === index ? 'ring-2 ring-primary' : ''">
              <div class="flex items-center gap-1">
                <span class="mr-1 touch-none cursor-grab select-none text-muted-foreground active:cursor-grabbing" title="拖曳排序" aria-hidden="true"
                  @pointerdown="startDrag(index, $event)" @pointermove="targetSection" @pointerup="dropSection"
                  @pointercancel="cancelDrag" @lostpointercapture="cancelDrag"><GripVertical class="size-5" /></span>
                <Label :for="`template-title-${section.key}`" class="sr-only">區塊 {{ index + 1 }} 標題</Label>
                <Input :id="`template-title-${section.key}`" v-model="section.title" maxlength="60" placeholder="區塊標題" required />
                <Button type="button" size="icon" variant="ghost" :disabled="index === 0" :aria-label="`往上移動區塊 ${index + 1}`" @click="moveSection(index, index - 1)"><ArrowUp class="size-4" /></Button>
                <Button type="button" size="icon" variant="ghost" :disabled="index === draft.sections.length - 1" :aria-label="`往下移動區塊 ${index + 1}`" @click="moveSection(index, index + 1)"><ArrowDown class="size-4" /></Button>
                <Button type="button" size="icon" variant="ghost" :disabled="draft.sections.length === 1" :aria-label="`移除區塊 ${index + 1}`" @click="draft.sections.splice(index, 1)"><Trash2 class="size-4" /></Button>
              </div>
              <Label :for="`template-instruction-${section.key}`" class="text-xs">生成指令</Label>
              <Textarea :id="`template-instruction-${section.key}`" v-model="section.instruction" required />
            </li>
          </ol>
          <div class="flex flex-wrap items-center justify-between gap-3">
            <Button type="button" variant="outline" size="sm" :disabled="draft.sections.length >= 12" @click="addSection"><Plus class="size-4" />新增區塊</Button>
            <div class="flex gap-2">
              <Button type="button" variant="outline" :disabled="busy" @click="draft = null; error = null">取消</Button>
              <Button type="submit" :disabled="busy">儲存範本</Button>
            </div>
          </div>
        </form>

        <section v-else-if="selected" class="flex flex-col gap-4 rounded-lg border border-border bg-card p-4" :aria-label="selected.name">
          <header class="flex flex-wrap items-start justify-between gap-3">
            <div class="flex flex-col gap-1">
              <h2 class="text-base font-semibold">{{ selected.name }}</h2>
              <p v-if="selected.description" class="text-sm text-muted-foreground">{{ selected.description }}</p>
              <p class="text-xs text-muted-foreground">{{ selected.isBuiltin ? "內建範本" : "自訂範本" }} · {{ SUMMARY_DETAIL_LABEL[selected.detailLevel] }}</p>
            </div>
            <div class="flex flex-wrap gap-2">
              <Button v-if="!selected.isBuiltin" variant="outline" size="sm" :disabled="busy" @click="openDraft(selected)">編輯</Button>
              <Button variant="outline" size="sm" :disabled="busy" @click="openDraft(selected, true)"><Copy class="size-4" aria-hidden="true" />複製為自訂</Button>
              <Button v-if="!selected.isDefault" variant="outline" size="sm" :disabled="busy" @click="setDefault(selected)">設為預設</Button>
              <Button variant="outline" size="sm" :disabled="busy" @click="exportTemplate(selected)">匯出 JSON</Button>
              <Button v-if="!selected.isBuiltin" variant="ghost" size="icon" class="size-8" :disabled="busy" aria-label="刪除範本" @click="pendingDelete = selected"><Trash2 class="size-4" aria-hidden="true" /></Button>
            </div>
          </header>
          <ol class="divide-y divide-border rounded-md border border-border">
            <li v-for="section in selected.sections" :key="section.key" class="px-3 py-2.5 text-sm">
              <p class="font-medium">{{ section.title }}</p>
              <p class="mt-0.5 whitespace-pre-wrap text-muted-foreground">{{ section.instruction }}</p>
            </li>
          </ol>
        </section>

        <section v-if="previewInput" aria-labelledby="template-preview-heading" class="flex flex-col gap-3 rounded-lg border border-border bg-card p-4">
          <h2 id="template-preview-heading" class="text-sm font-semibold">範本預覽</h2>
          <div class="flex flex-wrap items-end gap-3">
            <label class="flex flex-col gap-1 text-xs text-muted-foreground">
              預覽來源
              <select v-model="previewMeeting" :disabled="previewActive || previewStarting" class="h-8 max-w-72 rounded-md border border-input bg-background px-2 text-sm text-foreground">
                <option value="">內建範例</option>
                <option v-for="meeting in meetings" :key="meeting.id" :value="meeting.id">{{ meeting.title }}</option>
              </select>
            </label>
            <label v-if="models.summaryModels.length" class="flex flex-col gap-1 text-xs text-muted-foreground">
              摘要模型
              <select v-model="previewModel" :disabled="previewActive || previewStarting" class="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground">
                <option v-for="model in models.summaryModels" :key="model.id" :value="model.id">{{ model.name }}</option>
              </select>
            </label>
            <Button size="sm" :disabled="!previewModel || previewActive || previewStarting" @click="runPreview">試跑預覽</Button>
            <Button v-if="previewJob && previewActive" size="sm" variant="outline" @click="jobs.cancel(previewJob)">取消</Button>
          </div>
          <p v-if="!models.summaryModels.length && !models.loading" class="text-xs text-muted-foreground">請啟動 Ollama，並在模型管理確認模型已安裝。</p>
          <p v-if="previewError || previewJob?.errorMessage" class="text-sm text-destructive" role="alert">{{ previewError ?? previewJob?.errorMessage }}</p>
          <p v-else-if="previewJob && (previewActive || previewJob.status === 'cancelled')" class="text-xs text-muted-foreground" role="status">
            {{ STATUS_LABEL[previewJob.status] }}<span v-if="stageLabel(previewJob.stage)"> · {{ stageLabel(previewJob.stage) }}</span>
          </p>
          <div v-if="preview" class="space-y-3 border-t border-border pt-3" aria-label="預覽結果">
            <p class="text-xs text-muted-foreground">預覽結果 · {{ previewTitle }}</p>
            <div v-for="section in preview.sections" :key="section.key">
              <p class="text-sm font-medium">{{ section.title }}</p>
              <ul class="selectable list-disc pl-5 text-sm text-muted-foreground">
                <li v-for="(item, index) in section.items" :key="index">
                  {{ item.text }}
                  <span v-if="sourceSpeakerLabel(item, preview.speakerNames)" class="block text-xs">{{ sourceSpeakerLabel(item, preview.speakerNames) }}</span>
                </li>
              </ul>
            </div>
          </div>
        </section>
      </div>
    </div>

    <Dialog :open="pendingDelete !== null" @update:open="(visible) => { if (!visible && !busy) pendingDelete = null; }">
      <DialogContent v-if="pendingDelete">
        <DialogHeader>
          <DialogTitle>刪除「{{ pendingDelete.name }}」</DialogTitle>
          <DialogDescription>此範本將從選單移除。已生成的摘要仍可照常查看。</DialogDescription>
        </DialogHeader>
        <p v-if="error" class="text-sm text-destructive" role="alert">{{ error }}</p>
        <DialogFooter>
          <Button variant="outline" :disabled="busy" @click="pendingDelete = null">取消</Button>
          <Button variant="destructive" :disabled="busy" @click="deleteSelected">刪除範本</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>
</template>
