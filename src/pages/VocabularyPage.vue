<script setup lang="ts">
// Dictionary of terms (F-07): recognition prompts, replace rules, protected
// words. The preview runs the enabled entries the way a transcription does.
import { computed, onMounted, ref, watch } from "vue";
import { watchDebounced } from "@vueuse/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { toast } from "vue-sonner";
import { ArrowRight, Download, Loader2, PencilLine, Plus, Search, Trash2, Upload } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import EmptyState from "@/components/patterns/EmptyState.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { categoriesOf, countByKind, filterEntries, KIND_HINT, KIND_LABEL, KIND_ORDER } from "@/lib/vocabulary";
import type { VocabularyEntry, VocabularyInput, VocabularyKind, VocabularyPreview } from "@/types/backend";

const entries = ref<VocabularyEntry[] | null>(null);
const loadError = ref<string | null>(null);

async function load() {
  if (!inTauri()) {
    entries.value = [];
    return;
  }
  try {
    entries.value = await ipc.vocabularyList();
    loadError.value = null;
  } catch (e) {
    loadError.value = e instanceof IpcError ? e.message : "無法讀取專有名詞";
  }
}
onMounted(load);

const kind = ref<VocabularyKind>("replace");
const query = ref("");
const ALL = "__all__";
const NONE = "__none__";
const category = ref<string>(ALL);
const categories = computed(() => categoriesOf(entries.value ?? []));
const counts = computed(() => countByKind(entries.value ?? []));
const shown = computed(() =>
  filterEntries(entries.value ?? [], kind.value, query.value, category.value === ALL ? null : category.value === NONE ? "" : category.value),
);
watch(kind, () => (category.value = ALL));

// -- add / edit ---------------------------------------------------------------
/** The form keeps text fields as strings; the backend trims and drops empties. */
type Form = Required<Omit<VocabularyInput, "id">> & { id?: string; replacement: string; category: string; note: string };
const editing = ref<Form | null>(null);
const formError = ref<string | null>(null);
const saving = ref(false);

function startAdd() {
  formError.value = null;
  editing.value = { kind: kind.value, term: "", replacement: "", category: "", caseSensitive: false, wholeWord: false, enabled: true, note: "" };
}

function startEdit(e: VocabularyEntry) {
  formError.value = null;
  editing.value = {
    id: e.id,
    kind: e.kind,
    term: e.term,
    replacement: e.replacement ?? "",
    category: e.category ?? "",
    caseSensitive: e.caseSensitive,
    wholeWord: e.wholeWord,
    enabled: e.enabled,
    note: e.note ?? "",
  };
}

async function submit() {
  const e = editing.value;
  if (!e || saving.value) return;
  saving.value = true;
  formError.value = null;
  try {
    const saved = await ipc.vocabularySave(e);
    await load();
    editing.value = null;
    toast.success(e.id ? "已儲存" : `已加入「${saved.term}」`);
  } catch (err) {
    formError.value = err instanceof IpcError ? err.message : "沒有儲存";
  } finally {
    saving.value = false;
  }
}

async function toggle(e: VocabularyEntry, enabled: boolean) {
  try {
    await ipc.vocabularySave({ ...e, enabled });
    e.enabled = enabled;
    refreshPreview();
  } catch (err) {
    toast.error("沒有儲存", { description: err instanceof IpcError ? err.message : undefined });
  }
}

const deleting = ref<VocabularyEntry | null>(null);
async function confirmDelete() {
  const e = deleting.value;
  if (!e) return;
  try {
    await ipc.vocabularyDelete([e.id]);
    deleting.value = null;
    await load();
  } catch (err) {
    toast.error("刪除失敗", { description: err instanceof IpcError ? err.message : undefined });
  }
}

// -- import / export ----------------------------------------------------------
const FILE_FILTERS = [
  { name: "CSV（可用 Excel 編輯）", extensions: ["csv"] },
  { name: "JSON", extensions: ["json"] },
];

async function importFile() {
  const path = await open({ multiple: false, directory: false, title: "匯入專有名詞", filters: FILE_FILTERS });
  if (!path || Array.isArray(path)) return;
  try {
    const r = await ipc.vocabularyImport(path);
    await load();
    const parts = [`新增 ${r.added} 個`];
    if (r.duplicates) parts.push(`${r.duplicates} 個已存在，略過`);
    if (r.invalid.length) parts.push(`${r.invalid.length} 列無法讀取`);
    const detail = r.invalid.slice(0, 5).map((x) => `第 ${x.row} ${path.endsWith(".csv") ? "列" : "項"}：${x.reason}`).join("；");
    (r.invalid.length ? toast.warning : toast.success)(parts.join("，"), { description: detail || undefined });
  } catch (err) {
    toast.error("匯入失敗", { description: err instanceof IpcError ? err.message : undefined });
  }
}

async function exportFile() {
  const path = await save({ title: "匯出專有名詞", defaultPath: "專有名詞.csv", filters: FILE_FILTERS });
  if (!path) return;
  try {
    const n = await ipc.vocabularyExport(path);
    toast.success(`已匯出 ${n} 個詞`);
  } catch (err) {
    toast.error("匯出失敗", { description: err instanceof IpcError ? err.message : undefined });
  }
}

// -- preview ------------------------------------------------------------------
const sample = ref("");
const preview = ref<VocabularyPreview | null>(null);
const previewing = ref(false);
const previewError = ref<string | null>(null);
let previewSeq = 0;

async function refreshPreview() {
  if (!inTauri()) return;
  const seq = ++previewSeq;
  previewing.value = true;
  try {
    const p = await ipc.vocabularyPreview(sample.value);
    if (seq === previewSeq) {
      preview.value = p;
      previewError.value = null;
    }
  } catch (err) {
    if (seq === previewSeq) previewError.value = err instanceof IpcError ? err.message : "無法預覽";
  } finally {
    if (seq === previewSeq) previewing.value = false;
  }
}
watchDebounced(sample, refreshPreview, { debounce: 400 });
watch(entries, refreshPreview);
</script>

<template>
  <div>
    <PageHeader title="專有名詞" description="讓辨識結果寫對人名、產品名與術語。這裡的設定會用在之後的新辨識。">
      <template #actions>
        <Button variant="outline" size="sm" :disabled="!inTauri()" @click="importFile">
          <Upload class="size-4" aria-hidden="true" />匯入
        </Button>
        <Button variant="outline" size="sm" :disabled="!inTauri() || !entries?.length" @click="exportFile">
          <Download class="size-4" aria-hidden="true" />匯出
        </Button>
      </template>
    </PageHeader>

    <div class="flex gap-6 px-8 py-6">
      <section class="flex min-w-0 flex-1 flex-col gap-4" aria-label="詞彙清單">
        <Tabs v-model="kind">
          <TabsList>
            <TabsTrigger v-for="k in KIND_ORDER" :key="k" :value="k">
              {{ KIND_LABEL[k] }}<span class="ml-1 text-muted-foreground">{{ counts[k] }}</span>
            </TabsTrigger>
          </TabsList>
        </Tabs>
        <p class="text-xs text-muted-foreground">{{ KIND_HINT[kind] }}</p>

        <div class="flex items-center gap-2">
          <div class="relative flex-1">
            <Search class="absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden="true" />
            <Input v-model="query" class="pl-8" placeholder="搜尋詞、替換文字或備註" aria-label="搜尋" />
          </div>
          <Select v-if="categories.length > 1" v-model="category">
            <SelectTrigger class="w-36" aria-label="分類"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem :value="ALL">全部分類</SelectItem>
              <SelectItem v-for="c in categories" :key="c || NONE" :value="c || NONE">{{ c || "未分類" }}</SelectItem>
            </SelectContent>
          </Select>
          <Button :disabled="!inTauri()" @click="startAdd"><Plus class="size-4" aria-hidden="true" />新增</Button>
        </div>

        <p v-if="loadError" role="alert" class="text-sm text-destructive">{{ loadError }}</p>
        <div v-else-if="entries === null" class="flex flex-col gap-2">
          <Skeleton v-for="i in 4" :key="i" class="h-12 w-full" />
        </div>
        <EmptyState
          v-else-if="!shown.length"
          :title="query || category !== ALL ? '沒有符合的詞' : `還沒有${KIND_LABEL[kind]}`"
          :description="query || category !== ALL ? '換個關鍵字或分類試試。' : '按「新增」加入第一個，或從 CSV / JSON 匯入。'"
        />
        <ul v-else class="divide-y divide-border">
          <li v-for="e in shown" :key="e.id" class="group flex items-center gap-3 py-2.5">
            <Switch :model-value="e.enabled" :aria-label="`${e.enabled ? '停用' : '啟用'}「${e.term}」`" @update:model-value="toggle(e, $event)" />
            <div class="min-w-0 flex-1" :class="e.enabled ? '' : 'opacity-50'">
              <p class="flex flex-wrap items-center gap-x-2 text-sm">
                <span class="selectable font-medium">{{ e.term }}</span>
                <template v-if="e.kind === 'replace'">
                  <ArrowRight class="size-3.5 text-muted-foreground" aria-label="換成" />
                  <span v-if="e.replacement" class="selectable">{{ e.replacement }}</span>
                  <span v-else class="text-muted-foreground">（刪除）</span>
                </template>
              </p>
              <p v-if="e.category || e.caseSensitive || e.wholeWord || e.note" class="mt-0.5 flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
                <Badge v-if="e.category" variant="secondary" class="font-normal">{{ e.category }}</Badge>
                <span v-if="e.caseSensitive">區分大小寫</span>
                <span v-if="e.wholeWord">只比對完整單字</span>
                <span v-if="e.note" class="truncate">{{ e.note }}</span>
              </p>
            </div>
            <div class="flex shrink-0 gap-0.5 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
              <Button variant="ghost" size="icon" class="size-8" :aria-label="`編輯「${e.term}」`" @click="startEdit(e)">
                <PencilLine class="size-4" aria-hidden="true" />
              </Button>
              <Button variant="ghost" size="icon" class="size-8" :aria-label="`刪除「${e.term}」`" @click="deleting = e">
                <Trash2 class="size-4" aria-hidden="true" />
              </Button>
            </div>
          </li>
        </ul>
      </section>

      <aside class="flex w-96 shrink-0 flex-col gap-4" aria-label="預覽">
        <section aria-labelledby="preview-title" class="flex flex-col gap-3 rounded-lg border border-border bg-card px-4 py-4">
          <div>
            <h2 id="preview-title" class="text-sm font-medium">預覽</h2>
            <p class="text-xs text-muted-foreground">輸入一段文字，看辨識後會變成什麼：簡轉繁、替換規則與保留詞，和實際辨識相同。只套用已啟用的詞。</p>
          </div>
          <Textarea v-model="sample" rows="4" maxlength="5000" placeholder="例如：我们用拍森写了一个脚本" aria-label="預覽用的文字" />
          <div class="min-h-12 rounded-md bg-muted/40 px-3 py-2 text-sm" role="status" aria-live="polite">
            <Loader2 v-if="previewing && !preview?.text" class="size-4 animate-spin text-muted-foreground" aria-hidden="true" />
            <span v-else-if="sample.trim() && preview" class="selectable whitespace-pre-wrap">{{ preview.text }}</span>
            <span v-else class="text-muted-foreground">結果會顯示在這裡</span>
          </div>
          <p v-if="previewError" role="alert" class="text-xs text-destructive">{{ previewError }}</p>
        </section>

        <section v-if="preview && preview.promptTerms" aria-labelledby="prompt-title" class="flex flex-col gap-2 rounded-lg border border-border bg-card px-4 py-4">
          <h2 id="prompt-title" class="text-sm font-medium">辨識時送出的提示詞</h2>
          <p class="selectable text-xs leading-relaxed">{{ preview.prompt }}</p>
          <p class="text-xs" :class="preview.promptUsed < preview.promptTerms ? 'text-warning' : 'text-muted-foreground'">
            <template v-if="preview.promptUsed < preview.promptTerms">
              已啟用 {{ preview.promptTerms }} 個，只有前 {{ preview.promptUsed }} 個放得下（約 400 字上限）。可停用不常用的詞。
            </template>
            <template v-else>共 {{ preview.promptTerms }} 個詞。</template>
          </p>
        </section>
      </aside>
    </div>

    <Dialog :open="!!editing" @update:open="(o) => !o && (editing = null)">
      <DialogContent v-if="editing" class="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{{ editing.id ? "編輯" : "新增" }}{{ KIND_LABEL[editing.kind] }}</DialogTitle>
          <DialogDescription>{{ KIND_HINT[editing.kind] }}</DialogDescription>
        </DialogHeader>
        <form class="flex flex-col gap-4" @submit.prevent="submit">
          <div class="flex flex-col gap-1.5">
            <Label for="v-term">{{ editing.kind === "replace" ? "辨識出的寫法" : "詞" }}</Label>
            <Input id="v-term" v-model="editing.term" maxlength="100" autofocus />
          </div>
          <div v-if="editing.kind === 'replace'" class="flex flex-col gap-1.5">
            <Label for="v-repl">換成</Label>
            <Input id="v-repl" v-model="editing.replacement" maxlength="200" placeholder="留空就是刪除這個詞" />
          </div>
          <div v-if="editing.kind === 'replace'" class="flex flex-col gap-2">
            <label class="flex items-center gap-2 text-sm">
              <input v-model="editing.caseSensitive" type="checkbox" class="accent-primary" />區分大小寫
            </label>
            <label class="flex items-center gap-2 text-sm">
              <input v-model="editing.wholeWord" type="checkbox" class="accent-primary" />只比對完整單字（英文用，避免「AI」換掉「EMAIL」裡的 AI）
            </label>
          </div>
          <div class="grid grid-cols-2 gap-3">
            <div class="flex flex-col gap-1.5">
              <Label for="v-cat">分類</Label>
              <Input id="v-cat" v-model="editing.category" maxlength="30" list="v-categories" placeholder="可不填" />
              <datalist id="v-categories">
                <option v-for="c in categories.filter(Boolean)" :key="c" :value="c" />
              </datalist>
            </div>
            <div class="flex flex-col gap-1.5">
              <Label for="v-note">備註</Label>
              <Input id="v-note" v-model="editing.note" maxlength="200" placeholder="可不填" />
            </div>
          </div>
          <p v-if="formError" role="alert" class="text-sm text-destructive">{{ formError }}</p>
          <DialogFooter>
            <Button type="button" variant="ghost" @click="editing = null">取消</Button>
            <Button type="submit" :disabled="saving || !editing.term.trim()">
              <Loader2 v-if="saving" class="size-4 animate-spin" aria-hidden="true" />儲存
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>

    <Dialog :open="!!deleting" @update:open="(o) => !o && (deleting = null)">
      <DialogContent v-if="deleting" class="sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>刪除「{{ deleting.term }}」？</DialogTitle>
          <DialogDescription>已完成的逐字稿不受影響。只想暫時不用的話，可以改用左邊的開關停用。</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="ghost" @click="deleting = null">取消</Button>
          <Button variant="destructive" @click="confirmDelete">刪除</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>
</template>
