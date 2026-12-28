<script setup lang="ts">
// Export templates: what an exported file contains, in which order and
// style, with a live preview of the layout.
import { computed, onMounted, ref, watch } from "vue";
import { ArrowDown, ArrowUp, Copy, GripVertical, Loader2, Plus, Trash2 } from "@lucide/vue";
import { open, save } from "@tauri-apps/plugin-dialog";
import { watchDebounced } from "@vueuse/core";
import { toast } from "vue-sonner";
import ExportPaper from "@/components/export/ExportPaper.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { moved, useDragSort } from "@/lib/dragSort";
import {
  addableBlocks,
  BLOCK_INFO,
  DEFAULT_EXPORT,
  forgetTemplate,
  rememberedTemplate,
  rememberTemplate,
  templateDefaults,
  templateInput,
} from "@/lib/exporting";
import { ipc, IpcError } from "@/lib/ipc";
import type { ExportBlockKind, ExportPreview, ExportTemplate, ExportTemplateInput, MeetingSummary } from "@/types/backend";

const MAX_BLOCKS = 12;
/** Blocks get a key of their own while edited, so inputs keep their focus when sorted. */
type Draft = Omit<ExportTemplateInput, "blocks"> & { blocks: (ExportTemplateInput["blocks"][number] & { key: number })[] };

const templates = ref<ExportTemplate[]>([]);
const selectedId = ref("");
const selected = computed(() => templates.value.find((t) => t.id === selectedId.value));
const draft = ref<Draft | null>(null);
const draftId = ref<string | undefined>();
const loading = ref(true);
const busy = ref(false);
const error = ref<string | null>(null);
const pendingDelete = ref<ExportTemplate | null>(null);

let nextKey = 0;
const message = (e: unknown, fallback: string) => (e instanceof IpcError ? e.message : fallback);
const toInput = (d: Draft): ExportTemplateInput => ({ ...d, blocks: d.blocks.map(({ key: _key, ...b }) => b) });

async function load(preferred = selectedId.value) {
  try {
    const list = await ipc.exportTemplatesList();
    templates.value = list;
    selectedId.value = (list.find((t) => t.id === preferred) ?? list.find((t) => t.isDefault) ?? list[0])?.id ?? "";
  } catch (e) {
    error.value = message(e, "無法讀取匯出範本");
  } finally {
    loading.value = false;
  }
}

/** Edits `template`, or a new one that starts as its copy. */
function openDraft(template: ExportTemplate, name?: string) {
  error.value = null;
  draftId.value = name === undefined ? template.id : undefined;
  const input = templateInput(template);
  draft.value = {
    ...input,
    name: name ?? input.name,
    description: name === undefined ? input.description : "",
    blocks: input.blocks.map((b) => ({ ...b, key: nextKey++ })),
  };
}

function addTemplate() {
  const base = templates.value.find((t) => t.isBuiltin);
  if (base) openDraft(base, "新範本");
}

function copyName(name: string) {
  return `${Array.from(name).slice(0, 77).join("")} 複本`;
}

function addBlock(event: Event) {
  const select = event.target as HTMLSelectElement;
  const kind = select.value as ExportBlockKind;
  select.value = "";
  if (draft.value && BLOCK_INFO[kind]) draft.value.blocks.push({ kind, title: BLOCK_INFO[kind].title, text: "", key: nextKey++ });
}

function moveBlock(from: number, to: number) {
  if (draft.value) draft.value.blocks = moved(draft.value.blocks, from, to);
}
const drag = useDragSort(moveBlock);
const { dragging, target: dragTarget } = drag;

async function action(fallback: string, fn: () => Promise<void>) {
  if (busy.value) return;
  busy.value = true;
  error.value = null;
  try {
    await fn();
  } catch (e) {
    error.value = message(e, fallback);
  } finally {
    busy.value = false;
  }
}

function saveDraft() {
  const d = draft.value;
  if (!d) return;
  void action("無法儲存匯出範本", async () => {
    const saved = await ipc.exportTemplateSave(toInput(d), draftId.value);
    // The export dialog remembers this template's options: bring them up to date.
    if (rememberedTemplate() === saved.id) rememberTemplate(saved);
    draft.value = null;
    await load(saved.id);
    toast.success("已儲存範本");
  });
}

function deleteSelected() {
  const template = pendingDelete.value;
  if (!template) return;
  void action("無法刪除匯出範本", async () => {
    await ipc.exportTemplateDelete(template.id);
    pendingDelete.value = null;
    await load();
    const fallback = templates.value.find((t) => t.isDefault);
    if (rememberedTemplate() === template.id) fallback ? rememberTemplate(fallback) : forgetTemplate();
    toast.success("已刪除範本");
  });
}

function setDefault(template: ExportTemplate) {
  void action("無法設定預設範本", async () => {
    await ipc.exportTemplateSetDefault(template.id);
    // The dialog otherwise keeps opening with the last one used.
    rememberTemplate(template);
    await load(template.id);
  });
}

const filters = [{ name: "JSON", extensions: ["json"] }];

function importTemplate() {
  void action("無法匯入匯出範本", async () => {
    const path = await open({ title: "匯入匯出範本", multiple: false, filters });
    if (typeof path !== "string") return;
    const result = await ipc.exportTemplateImport(path);
    await load(result.id);
    toast.success("已匯入自訂範本");
  });
}

function saveAsJson(template: ExportTemplate) {
  void action("無法儲存 JSON 檔", async () => {
    const path = await save({ title: "儲存匯出範本", defaultPath: "匯出範本.json", filters });
    if (!path) return;
    await ipc.exportTemplateExport(template.id, path);
    toast.success("已儲存 JSON 檔");
  });
}

// -- preview -----------------------------------------------------------------

const meetings = ref<MeetingSummary[]>([]);
const previewMeeting = ref("");
const preview = ref<{ template: ExportTemplateInput; result: ExportPreview } | null>(null);
const previewError = ref<string | null>(null);
const previewing = ref(false);
const previewInput = computed(() => (draft.value ? toInput(draft.value) : selected.value ? templateInput(selected.value) : null));

let attempt = 0;
async function loadPreview() {
  const template = previewInput.value;
  if (!template) return;
  const mine = ++attempt;
  previewing.value = true;
  try {
    const options = { ...DEFAULT_EXPORT, ...templateDefaults(template), format: "docx" as const, template };
    const result = await ipc.exportPreview(previewMeeting.value || null, options);
    if (mine !== attempt) return;
    preview.value = { template, result };
    previewError.value = null;
  } catch (e) {
    if (mine === attempt) previewError.value = message(e, "無法產生預覽");
  } finally {
    if (mine === attempt) previewing.value = false;
  }
}
watch([selectedId, previewMeeting], () => void loadPreview());
watchDebounced(draft, loadPreview, { debounce: 250, deep: true });

onMounted(async () => {
  await load();
  try {
    meetings.value = (await ipc.meetingsList(200)).filter((m) => m.transcriptStatus === "done");
  } catch {
    // The made-up meeting still works.
  }
});

const STYLES = [
  { key: "look", label: "樣式", options: { plain: "簡潔", formal: "正式" } },
  { key: "infoStyle", label: "會議資訊", options: { list: "條列", table: "表格" } },
  { key: "decisionStyle", label: "決議", options: { list: "條列", table: "編號表格" } },
  { key: "lineStyle", label: "逐字稿", options: { segments: "逐段", merged: "合併同一講者", table: "三欄表格" } },
] as const;
const SHOW = [
  { key: "speakers", label: "講者名稱" },
  { key: "timestamps", label: "逐字稿時間戳記" },
  { key: "citations", label: "摘要引用的時間點" },
  { key: "pageNumbers", label: "Word 頁尾頁碼" },
] as const;
const styleText = (t: ExportTemplateInput) =>
  STYLES.map((s) => `${s.label}：${(s.options as Record<string, string>)[t[s.key]]}`).join(" · ");
const showText = (t: ExportTemplateInput) => SHOW.filter((s) => t[s.key]).map((s) => s.label).join("、") || "無";
</script>

<template>
  <div>
    <div class="flex flex-wrap items-center justify-between gap-3">
      <p class="text-sm text-muted-foreground">設定匯出 Word、Markdown 與純文字時的內容、順序與樣式。</p>
      <div class="flex gap-2">
        <Button variant="outline" size="sm" :disabled="busy || !!draft" @click="importTemplate">匯入 JSON</Button>
        <Button size="sm" :disabled="busy || !!draft || !templates.length" @click="addTemplate"><Plus class="size-4" aria-hidden="true" />新增範本</Button>
      </div>
    </div>

    <div class="mt-4 grid items-start gap-5 md:grid-cols-[13rem_minmax(0,1fr)]">
      <nav class="flex flex-col gap-1" aria-label="匯出範本清單">
        <p v-if="loading" class="text-sm text-muted-foreground" role="status">正在讀取範本…</p>
        <Button
          v-for="t in templates"
          :key="t.id"
          :variant="t.id === selectedId ? 'secondary' : 'ghost'"
          class="justify-start"
          :aria-pressed="t.id === selectedId"
          :disabled="busy || !!draft"
          @click="selectedId = t.id"
        >
          <span class="min-w-0 flex-1 truncate text-left">{{ t.name }}</span>
          <Badge v-if="t.isDefault" variant="outline">預設</Badge>
        </Button>
      </nav>

      <div class="grid min-w-0 items-start gap-5 xl:grid-cols-[minmax(0,5fr)_minmax(0,6fr)]">
        <div class="flex min-w-0 flex-col gap-3">
          <p v-if="error" class="text-sm text-destructive" role="alert">{{ error }}</p>

          <form v-if="draft" class="flex flex-col gap-4 rounded-lg border border-border bg-card p-4" @submit.prevent="saveDraft">
            <div class="flex flex-col gap-1.5">
              <Label for="export-template-name">範本名稱</Label>
              <Input id="export-template-name" v-model="draft.name" maxlength="80" required />
            </div>
            <div class="flex flex-col gap-1.5">
              <Label for="export-template-description">描述</Label>
              <Input id="export-template-description" v-model="draft.description" maxlength="400" placeholder="顯示在匯出視窗的範本名稱下方" />
            </div>

            <div class="flex flex-col gap-2">
              <p class="text-sm font-medium">區塊與順序</p>
              <ol class="flex flex-col gap-2" aria-label="匯出區塊">
                <li
                  v-for="(b, i) in draft.blocks"
                  :key="b.key"
                  :data-sort-index="i"
                  class="flex flex-col gap-1.5 rounded-md border border-border p-2"
                  :class="dragging === i ? 'opacity-60' : dragging !== null && dragTarget === i ? 'ring-2 ring-primary' : ''"
                >
                  <div class="flex items-center gap-1">
                    <span
                      class="touch-none cursor-grab select-none text-muted-foreground active:cursor-grabbing"
                      title="拖曳排序"
                      aria-hidden="true"
                      @pointerdown="drag.start(i, $event)"
                      @pointermove="drag.over"
                      @pointerup="drag.drop"
                      @pointercancel="drag.cancel"
                      @lostpointercapture="drag.cancel"
                    ><GripVertical class="size-5" /></span>
                    <span v-if="b.kind === 'info'" class="min-w-0 flex-1 px-1 text-sm font-medium">會議資訊</span>
                    <Input v-else v-model="b.title" class="min-w-0 flex-1" maxlength="60" :aria-label="`區塊 ${i + 1} 標題`" placeholder="區塊標題" required />
                    <Button type="button" size="icon-sm" variant="ghost" :disabled="i === 0" :aria-label="`往上移動區塊 ${i + 1}`" @click="moveBlock(i, i - 1)"><ArrowUp class="size-4" /></Button>
                    <Button type="button" size="icon-sm" variant="ghost" :disabled="i === draft.blocks.length - 1" :aria-label="`往下移動區塊 ${i + 1}`" @click="moveBlock(i, i + 1)"><ArrowDown class="size-4" /></Button>
                    <Button type="button" size="icon-sm" variant="ghost" :disabled="draft.blocks.length === 1" :aria-label="`移除區塊 ${i + 1}`" @click="draft.blocks.splice(i, 1)"><Trash2 class="size-4" /></Button>
                  </div>
                  <p class="px-1 text-xs text-muted-foreground">{{ BLOCK_INFO[b.kind].hint }}</p>
                  <Textarea v-if="b.kind === 'text'" v-model="b.text" maxlength="2000" :aria-label="`區塊 ${i + 1} 文字`" placeholder="例如：如有疑問，請於三日內提出。" />
                </li>
              </ol>
              <select
                class="h-9 rounded-md border border-input bg-background px-2 text-sm disabled:opacity-50"
                aria-label="新增區塊"
                :disabled="draft.blocks.length >= MAX_BLOCKS"
                @change="addBlock"
              >
                <option value="">＋ 新增區塊…</option>
                <option v-for="k in addableBlocks(draft.blocks)" :key="k" :value="k">{{ BLOCK_INFO[k].label }}</option>
              </select>
            </div>

            <div class="grid grid-cols-2 gap-3">
              <label v-for="s in STYLES" :key="s.key" class="flex flex-col gap-1 text-xs text-muted-foreground">
                {{ s.label }}
                <select v-model="draft[s.key]" class="h-9 rounded-md border border-input bg-background px-2 text-sm text-foreground">
                  <option v-for="(label, value) in s.options" :key="value" :value="value">{{ label }}</option>
                </select>
              </label>
              <label class="flex flex-col gap-1 text-xs text-muted-foreground">
                Word 字級
                <select v-model.number="draft.fontPt" class="h-9 rounded-md border border-input bg-background px-2 text-sm text-foreground">
                  <option v-for="n in 13" :key="n" :value="n + 7">{{ n + 7 }} pt</option>
                </select>
              </label>
            </div>
            <fieldset class="flex flex-wrap gap-x-5 gap-y-2">
              <legend class="mb-1.5 text-sm font-medium">顯示</legend>
              <label v-for="s in SHOW" :key="s.key" class="flex items-center gap-2 text-sm">
                <input v-model="draft[s.key]" type="checkbox" class="accent-primary" />{{ s.label }}
              </label>
            </fieldset>
            <div class="flex justify-end gap-2">
              <Button type="button" variant="outline" :disabled="busy" @click="draft = null; error = null">取消</Button>
              <Button type="submit" :disabled="busy">儲存範本</Button>
            </div>
          </form>

          <section v-else-if="selected" class="flex flex-col gap-4 rounded-lg border border-border bg-card p-4" :aria-label="selected.name">
            <header class="flex flex-col gap-1">
              <h2 class="text-base font-semibold">{{ selected.name }}</h2>
              <p v-if="selected.description" class="text-sm text-muted-foreground">{{ selected.description }}</p>
              <p class="text-xs text-muted-foreground">{{ selected.isBuiltin ? "內建範本，可複製後編輯" : "自訂範本" }}</p>
            </header>
            <div class="flex flex-wrap gap-2">
              <Button v-if="!selected.isBuiltin" variant="outline" size="sm" :disabled="busy" @click="openDraft(selected)">編輯</Button>
              <Button variant="outline" size="sm" :disabled="busy" @click="openDraft(selected, copyName(selected.name))"><Copy class="size-4" aria-hidden="true" />複製為自訂</Button>
              <Button v-if="!selected.isDefault" variant="outline" size="sm" :disabled="busy" @click="setDefault(selected)">設為預設</Button>
              <Button variant="outline" size="sm" :disabled="busy" @click="saveAsJson(selected)">匯出 JSON</Button>
              <Button v-if="!selected.isBuiltin" variant="ghost" size="icon-sm" :disabled="busy" aria-label="刪除範本" @click="pendingDelete = selected"><Trash2 class="size-4" aria-hidden="true" /></Button>
            </div>
            <ol class="divide-y divide-border rounded-md border border-border">
              <li v-for="(b, i) in selected.blocks" :key="i" class="px-3 py-2 text-sm">
                <p class="font-medium">{{ b.kind === "info" ? "會議資訊" : b.title }}</p>
                <p class="text-xs text-muted-foreground">{{ BLOCK_INFO[b.kind].hint }}</p>
              </li>
            </ol>
            <p class="text-xs text-muted-foreground">{{ styleText(selected) }} · Word 字級：{{ selected.fontPt }} pt<br />顯示：{{ showText(selected) }}</p>
          </section>
        </div>

        <section v-if="previewInput" class="flex min-w-0 flex-col gap-2 xl:sticky xl:top-6" aria-labelledby="export-template-preview">
          <div class="flex flex-wrap items-center gap-2">
            <h2 id="export-template-preview" class="text-sm font-semibold">版面預覽</h2>
            <Loader2 v-if="previewing" class="size-3.5 animate-spin text-muted-foreground" aria-label="更新中" />
            <select v-model="previewMeeting" aria-label="預覽資料" class="ml-auto h-8 max-w-60 rounded-md border border-input bg-background px-2 text-sm">
              <option value="">虛構範例</option>
              <option v-for="m in meetings" :key="m.id" :value="m.id">{{ m.title }}</option>
            </select>
          </div>
          <p v-for="n in preview?.result.notes" :key="n" class="text-xs text-warning">{{ n }}</p>
          <p v-if="previewError" class="text-xs text-destructive" role="alert">{{ previewError }}</p>
          <div class="max-h-[calc(100vh-12rem)] min-h-48 overflow-auto rounded-md border border-border bg-muted p-4" role="region" aria-label="範本版面預覽" tabindex="0">
            <ExportPaper
              v-if="preview"
              :blocks="preview.result.blocks"
              :template="preview.template"
              :footer="preview.template.pageNumbers"
              :truncated="preview.result.truncated"
            />
          </div>
        </section>
      </div>
    </div>

    <Dialog :open="pendingDelete !== null" @update:open="(visible) => { if (!visible && !busy) pendingDelete = null; }">
      <DialogContent v-if="pendingDelete">
        <DialogHeader>
          <DialogTitle>刪除「{{ pendingDelete.name }}」</DialogTitle>
          <DialogDescription>此範本將從匯出視窗移除。已匯出的檔案不受影響。</DialogDescription>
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
