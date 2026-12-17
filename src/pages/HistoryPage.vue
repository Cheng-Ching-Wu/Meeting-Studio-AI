<script setup lang="ts">
// Meeting library (F-10): list / card views, full-text search over titles,
// the current transcript and the current summary, and filters.
import { computed, onMounted, ref, watch } from "vue";
import { RouterLink, useRouter } from "vue-router";
import { toast } from "vue-sonner";
import { useLocalStorage, watchDebounced } from "@vueuse/core";
import {
  Archive,
  ArchiveRestore,
  AudioLines,
  Copy,
  Download,
  FileText,
  Filter as FilterIcon,
  LayoutGrid,
  List,
  MoreHorizontal,
  Pencil,
  Plus,
  Search,
  Sparkles,
  Star,
  Tag,
  Trash2,
  Users,
  X,
} from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import EmptyState from "@/components/patterns/EmptyState.vue";
import MeetingDeleteDialog from "@/components/history/MeetingDeleteDialog.vue";
import MeetingEditDialog from "@/components/history/MeetingEditDialog.vue";
import ExportDialog from "@/components/export/ExportDialog.vue";
import AudioExportDialog from "@/components/export/AudioExportDialog.vue";
import TagsAddDialog from "@/components/history/TagsAddDialog.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import { formatClock, formatDurationLong } from "@/lib/format";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import {
  activeFilterCount,
  batchFlag,
  canGenerateSummary,
  dateRangeProblem,
  highlightParts,
  HIT_SOURCE_LABEL,
  groupByDate,
  keepListed,
  localTime,
  meetingRoute,
  NO_FILTERS,
  selectionState,
  SUMMARY_STATUS_LABEL,
  toQuery,
  type LibraryFilters,
} from "@/lib/library";
import { MEETING_STATUS_LABEL } from "@/lib/meetings";
import { useJobsStore } from "@/stores/jobs";
import type { DeleteReport, LibraryItem, SummaryStatus, TagCount, TranscriptStatus } from "@/types/backend";

const LIMIT = 200;
const jobs = useJobsStore();
const router = useRouter();
const view = useLocalStorage<"list" | "cards">("history.view", "list");
const filters = ref<LibraryFilters>({ ...NO_FILTERS, tags: [], transcriptStatus: [], summaryStatus: [] });
const items = ref<LibraryItem[] | null>(null);
const total = ref(0);
const tags = ref<TagCount[]>([]);
const error = ref<string | null>(null);
/** The text the shown results were searched with (highlights follow it, not the box). */
const searched = ref("");
const rangeError = computed(() => dateRangeProblem(filters.value));
const filterCount = computed(() => activeFilterCount(filters.value));

let attempt = 0;
async function load() {
  if (!inTauri()) {
    items.value = [];
    return;
  }
  if (rangeError.value) return;
  const mine = ++attempt;
  const query = toQuery(filters.value, LIMIT);
  try {
    const [page, tagList] = await Promise.all([ipc.meetingsSearch(query), ipc.tagsList()]);
    if (mine !== attempt) return;
    items.value = page.items;
    total.value = page.total;
    tags.value = tagList;
    searched.value = query.text ?? "";
    selected.value = keepListed(selected.value, page.items.map((m) => m.id));
    error.value = null;
  } catch (e) {
    if (mine === attempt) error.value = e instanceof IpcError ? e.message : "無法讀取會議清單";
  }
}

onMounted(load);
// Typing waits a moment; every other filter applies at once.
watchDebounced(() => filters.value.text, load, { debounce: 250 });
// Listed field by field: reading `text` here would skip the debounce.
watch(() => {
  const f = filters.value;
  return JSON.stringify([f.dateFrom, f.dateTo, f.tags, f.transcriptStatus, f.summaryStatus, f.favoriteOnly, f.archived, f.sort]);
}, load);
// Statuses change as jobs finish.
watchDebounced(() => jobs.jobs.filter((j) => j.meetingId).map((j) => j.status).join(), load, { debounce: 500 });

function toggle<T>(list: T[], value: T, on: boolean): T[] {
  return on ? [...new Set([...list, value])] : list.filter((x) => x !== value);
}
function checked(e: Event) {
  return (e.target as HTMLInputElement).checked;
}
function clearFilters() {
  filters.value = { ...NO_FILTERS, text: filters.value.text, sort: filters.value.sort, tags: [], transcriptStatus: [], summaryStatus: [] };
}

const TRANSCRIPT_OPTIONS: TranscriptStatus[] = ["done", "processing", "queued", "failed", "none"];
const SUMMARY_OPTIONS: SummaryStatus[] = ["done", "stale", "none", "processing", "queued", "failed"];
const ARCHIVE_OPTIONS = [
  { value: "exclude", label: "不含封存" },
  { value: "only", label: "只看封存" },
  { value: "include", label: "全部" },
] as const;

const TONE: Record<string, string> = {
  done: "text-success",
  failed: "text-destructive",
  stale: "text-warning",
  processing: "text-primary",
  queued: "text-muted-foreground",
  none: "text-muted-foreground",
};

const searching = computed(() => !!searched.value);
const summaryLine = computed(() => {
  const n = items.value?.length ?? 0;
  if (!items.value) return "";
  const what = searching.value ? `找到 ${total.value} 場符合「${searched.value}」的會議` : `共 ${total.value} 場會議`;
  return total.value > n ? `${what}，顯示前 ${n} 場` : what;
});
// -- selection and actions -----------------------------------------------------
const selected = ref(new Set<string>());
const shownIds = computed(() => (items.value ?? []).map((m) => m.id));
const selection = computed(() => selectionState(shownIds.value, selected.value));
const picked = computed(() => (items.value ?? []).filter((m) => selected.value.has(m.id)));
function pick(id: string, on: boolean) {
  const next = new Set(selected.value);
  if (on) next.add(id);
  else next.delete(id);
  selected.value = next;
}
function pickAll(on: boolean) {
  selected.value = on ? new Set(shownIds.value) : new Set();
}

const busy = ref(false);
async function run(action: () => Promise<unknown>, failure: string, success?: string) {
  if (busy.value) return;
  busy.value = true;
  try {
    await action();
    if (success) toast.success(success);
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : failure);
  } finally {
    busy.value = false;
    await load();
  }
}

function setFlags(ids: string[], flags: { favorite?: boolean; archived?: boolean }, success?: string) {
  void run(() => ipc.meetingsSetFlags(ids, flags), "無法更新會議", success);
}
function batchFavorite() {
  const on = batchFlag(picked.value, "isFavorite");
  setFlags([...selected.value], { favorite: on }, on ? "已加入我的最愛" : "已移出我的最愛");
}
function batchArchive() {
  const on = batchFlag(picked.value, "isArchived");
  setFlags([...selected.value], { archived: on }, on ? `已封存 ${selected.value.size} 場會議` : `已取消封存 ${selected.value.size} 場會議`);
}
function archiveOne(m: LibraryItem) {
  setFlags([m.id], { archived: !m.isArchived }, m.isArchived ? "已取消封存" : "已封存，可在篩選中選「只看封存」找到");
}

function duplicate(m: LibraryItem) {
  void run(async () => {
    const id = await ipc.meetingDuplicate(m.id);
    toast.success(`已建立「${m.title}」的副本`, {
      description: "副本與原會議共用音訊檔，不會多占空間。",
      action: { label: "開啟", onClick: () => void router.push({ name: "meeting", params: { id } }) },
    });
  }, "無法複製會議");
}

const editing = ref<LibraryItem | null>(null);
const exportId = ref<string | null>(null);
const audioExportId = ref<string | null>(null);
const deleteIds = ref<string[]>([]);
const tagIds = ref<string[]>([]);
function onSaved() {
  editing.value = null;
  tagIds.value = [];
  void load();
}
function onDeleted(r: DeleteReport) {
  deleteIds.value = [];
  toast.success(`已刪除 ${r.deleted} 場會議`, {
    description: r.filesPending ? `${r.filesPending} 個檔案正被其他程式使用，會在下次啟動時再刪除。` : undefined,
  });
  void load();
}

/** Date sections when sorted by date; one unlabelled section otherwise. */
const grouped = computed(() => filters.value.sort !== "title");
const groups = computed(() =>
  grouped.value ? groupByDate(items.value ?? []) : [{ date: "all", label: "", items: items.value ?? [] }],
);

const nothingAtAll = computed(() => items.value?.length === 0 && !searching.value && filterCount.value === 0);
</script>

<template>
  <div>
    <PageHeader title="歷史會議" description="搜尋標題、逐字稿與摘要內容，或依日期、標籤、狀態篩選。">
      <template #actions>
        <Button size="sm" as-child>
          <RouterLink :to="{ name: 'new-meeting' }"><Plus class="size-4" aria-hidden="true" />新增會議</RouterLink>
        </Button>
      </template>
    </PageHeader>

    <div class="flex flex-wrap items-center gap-2 border-b border-border px-8 py-3">
      <div class="relative w-80 max-w-full">
        <Search class="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" aria-hidden="true" />
        <Input
          v-model="filters.text"
          class="h-8 pl-8 pr-7 text-sm"
          placeholder="搜尋標題、逐字稿、摘要"
          aria-label="搜尋會議"
          maxlength="200"
          @keydown.escape="filters.text = ''"
        />
        <button
          v-if="filters.text"
          type="button"
          class="absolute right-1.5 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:text-foreground"
          aria-label="清除搜尋"
          @click="filters.text = ''"
        >
          <X class="size-3.5" aria-hidden="true" />
        </button>
      </div>

      <Popover>
        <PopoverTrigger as-child>
          <Button variant="ghost" size="sm" :class="filterCount ? 'text-primary' : ''">
            <FilterIcon class="size-4" aria-hidden="true" />篩選
            <Badge v-if="filterCount" variant="secondary" class="px-1.5 font-normal">{{ filterCount }}</Badge>
          </Button>
        </PopoverTrigger>
        <PopoverContent align="start" class="flex max-h-[70vh] w-80 flex-col gap-4 overflow-y-auto">
          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">會議日期</legend>
            <div class="flex items-center gap-2">
              <Input v-model="filters.dateFrom" type="date" class="h-8 text-sm" aria-label="開始日期" />
              <span class="text-xs text-muted-foreground">到</span>
              <Input v-model="filters.dateTo" type="date" class="h-8 text-sm" aria-label="結束日期" />
            </div>
            <p v-if="rangeError" class="text-xs text-destructive" role="alert">{{ rangeError }}</p>
          </fieldset>

          <fieldset v-if="tags.length" class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">標籤</legend>
            <div class="flex flex-wrap gap-x-3 gap-y-1.5">
              <label v-for="t in tags" :key="t.name" class="flex items-center gap-1.5 text-sm">
                <input
                  type="checkbox"
                  class="accent-primary"
                  :checked="filters.tags.includes(t.name)"
                  @change="filters.tags = toggle(filters.tags, t.name, checked($event))"
                />
                {{ t.name }}<span class="text-xs text-muted-foreground">{{ t.count }}</span>
              </label>
            </div>
            <p class="text-xs text-muted-foreground">勾選多個時，只列出同時有這些標籤的會議。</p>
          </fieldset>

          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">逐字稿狀態</legend>
            <div class="flex flex-wrap gap-x-3 gap-y-1.5">
              <label v-for="s in TRANSCRIPT_OPTIONS" :key="s" class="flex items-center gap-1.5 text-sm">
                <input
                  type="checkbox"
                  class="accent-primary"
                  :checked="filters.transcriptStatus.includes(s)"
                  @change="filters.transcriptStatus = toggle(filters.transcriptStatus, s, checked($event))"
                />
                {{ MEETING_STATUS_LABEL[s] }}
              </label>
            </div>
          </fieldset>

          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">摘要狀態</legend>
            <div class="flex flex-wrap gap-x-3 gap-y-1.5">
              <label v-for="s in SUMMARY_OPTIONS" :key="s" class="flex items-center gap-1.5 text-sm">
                <input
                  type="checkbox"
                  class="accent-primary"
                  :checked="filters.summaryStatus.includes(s)"
                  @change="filters.summaryStatus = toggle(filters.summaryStatus, s, checked($event))"
                />
                {{ SUMMARY_STATUS_LABEL[s] }}
              </label>
            </div>
          </fieldset>

          <label class="flex items-center justify-between gap-2 text-sm">
            只看我的最愛
            <Switch v-model="filters.favoriteOnly" aria-label="只看我的最愛" />
          </label>

          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">封存</legend>
            <div class="flex flex-wrap gap-x-3 gap-y-1.5">
              <label v-for="o in ARCHIVE_OPTIONS" :key="o.value" class="flex items-center gap-1.5 text-sm">
                <input v-model="filters.archived" type="radio" name="archived" class="accent-primary" :value="o.value" />
                {{ o.label }}
              </label>
            </div>
          </fieldset>

          <Button variant="outline" size="sm" :disabled="!filterCount" @click="clearFilters">清除篩選</Button>
        </PopoverContent>
      </Popover>

      <Select v-model="filters.sort">
        <SelectTrigger size="sm" class="w-36" aria-label="排序"><SelectValue /></SelectTrigger>
        <SelectContent>
          <SelectItem value="dateDesc">日期：新到舊</SelectItem>
          <SelectItem value="dateAsc">日期：舊到新</SelectItem>
          <SelectItem value="title">名稱</SelectItem>
        </SelectContent>
      </Select>

      <div class="ml-auto flex items-center gap-1" role="group" aria-label="顯示方式">
        <Button variant="ghost" size="icon" class="size-8" :class="view === 'list' ? 'bg-accent' : ''" :aria-pressed="view === 'list'" aria-label="清單" @click="view = 'list'">
          <List class="size-4" aria-hidden="true" />
        </Button>
        <Button variant="ghost" size="icon" class="size-8" :class="view === 'cards' ? 'bg-accent' : ''" :aria-pressed="view === 'cards'" aria-label="卡片" @click="view = 'cards'">
          <LayoutGrid class="size-4" aria-hidden="true" />
        </Button>
      </div>
    </div>

    <div class="px-8 py-4">
      <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
      <div v-else-if="items === null" class="flex flex-col gap-2">
        <Skeleton v-for="i in 4" :key="i" class="h-16 w-full" />
      </div>
      <EmptyState v-else-if="nothingAtAll" :icon="AudioLines" title="還沒有會議" description="匯入一段會議錄音，就會在這裡出現。">
        <Button size="sm" as-child><RouterLink :to="{ name: 'new-meeting' }">新增會議</RouterLink></Button>
      </EmptyState>
      <template v-else>
        <div class="mb-3 flex min-h-8 flex-wrap items-center gap-2">
          <label v-if="items.length" class="flex items-center gap-2 text-xs text-muted-foreground">
            <input
              type="checkbox"
              class="accent-primary"
              aria-label="全選"
              :checked="selection === 'all'"
              :indeterminate="selection === 'some'"
              @change="pickAll(checked($event))"
            />
          </label>
          <template v-if="selected.size">
            <span class="text-xs font-medium" role="status">已選 {{ selected.size }} 場</span>
            <Button variant="ghost" size="sm" class="h-7 px-2 text-xs" :disabled="busy" @click="batchFavorite">
              <Star class="size-3.5" aria-hidden="true" />{{ batchFlag(picked, "isFavorite") ? "加入最愛" : "移出最愛" }}
            </Button>
            <Button variant="ghost" size="sm" class="h-7 px-2 text-xs" :disabled="busy" @click="batchArchive">
              <Archive class="size-3.5" aria-hidden="true" />{{ batchFlag(picked, "isArchived") ? "封存" : "取消封存" }}
            </Button>
            <Button variant="ghost" size="sm" class="h-7 px-2 text-xs" :disabled="busy" @click="tagIds = [...selected]">
              <Tag class="size-3.5" aria-hidden="true" />加標籤
            </Button>
            <Button variant="ghost" size="sm" class="h-7 px-2 text-xs text-destructive hover:text-destructive" :disabled="busy" @click="deleteIds = [...selected]">
              <Trash2 class="size-3.5" aria-hidden="true" />刪除
            </Button>
            <Button variant="ghost" size="sm" class="h-7 px-2 text-xs" @click="pickAll(false)">取消選取</Button>
          </template>
          <p v-else class="text-xs text-muted-foreground" role="status">{{ summaryLine }}</p>
        </div>
        <EmptyState
          v-if="!items.length"
          :icon="Search"
          title="沒有符合的會議"
          :description="searching ? '換個關鍵字，或放寬篩選條件。' : '放寬篩選條件看看。'"
        >
          <Button v-if="filterCount" size="sm" variant="outline" @click="clearFilters">清除篩選</Button>
        </EmptyState>

        <section v-for="g in groups" :key="g.date" class="mb-5 last:mb-0" :aria-label="g.label || '會議'">
        <h2
          v-if="g.label"
          class="sticky top-0 z-10 mb-1 flex items-baseline gap-2 border-b border-border bg-background/95 py-1.5 text-xs font-medium backdrop-blur"
        >
          {{ g.label }}
          <span v-if="g.label !== g.date" class="font-normal text-muted-foreground">{{ g.date }}</span>
          <span class="font-normal text-muted-foreground">· {{ g.items.length }} 場</span>
        </h2>
        <ul :class="view === 'cards' ? 'grid grid-cols-[repeat(auto-fill,minmax(18rem,1fr))] gap-3 pt-2' : 'divide-y divide-border'">
          <li
            v-for="m in g.items"
            :key="m.id"
            class="flex min-w-0 flex-col gap-1.5"
            :class="view === 'cards' ? 'rounded-lg border border-border p-4' : 'px-2 py-3'"
          >
            <div class="flex min-w-0 items-start gap-2">
              <input
                type="checkbox"
                class="mt-1 shrink-0 accent-primary"
                :aria-label="`選取「${m.title}」`"
                :checked="selected.has(m.id)"
                @change="pick(m.id, checked($event))"
              />
              <button
                type="button"
                class="mt-0.5 shrink-0 rounded text-muted-foreground hover:text-warning focus-visible:outline-2 focus-visible:outline-ring"
                :class="m.isFavorite ? 'text-warning' : ''"
                :aria-label="m.isFavorite ? '移出我的最愛' : '加入我的最愛'"
                :aria-pressed="m.isFavorite"
                :disabled="busy"
                @click="setFlags([m.id], { favorite: !m.isFavorite })"
              >
                <Star class="size-4" :class="m.isFavorite ? 'fill-current' : ''" aria-hidden="true" />
              </button>
              <RouterLink
                :to="meetingRoute(m, undefined, searched)"
                class="min-w-0 flex-1 truncate text-sm font-medium hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                :title="`開啟${m.lastTab === 'summary' ? '摘要' : '逐字稿'}`"
              >
                <template v-for="(p, i) in highlightParts(m.title, searched)" :key="i">
                  <mark v-if="p.match" class="rounded-sm bg-primary/20 text-inherit">{{ p.text }}</mark><template v-else>{{ p.text }}</template>
                </template>
              </RouterLink>
              <Badge v-if="m.isArchived" variant="outline" class="shrink-0 font-normal">已封存</Badge>
              <DropdownMenu>
                <DropdownMenuTrigger as-child>
                  <Button variant="ghost" size="icon" class="-my-1 size-7 shrink-0" :aria-label="`「${m.title}」的更多操作`">
                    <MoreHorizontal class="size-4" aria-hidden="true" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem @select="editing = m"><Pencil class="size-4" aria-hidden="true" />編輯資訊</DropdownMenuItem>
                  <DropdownMenuItem @select="exportId = m.id"><Download class="size-4" aria-hidden="true" />匯出逐字稿…</DropdownMenuItem>
                  <DropdownMenuItem @select="audioExportId = m.id"><AudioLines class="size-4" aria-hidden="true" />下載音檔…</DropdownMenuItem>
                  <DropdownMenuItem :disabled="busy" @select="duplicate(m)"><Copy class="size-4" aria-hidden="true" />建立副本</DropdownMenuItem>
                  <DropdownMenuItem :disabled="busy" @select="archiveOne(m)">
                    <component :is="m.isArchived ? ArchiveRestore : Archive" class="size-4" aria-hidden="true" />{{ m.isArchived ? "取消封存" : "封存" }}
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem variant="destructive" @select="deleteIds = [m.id]"><Trash2 class="size-4" aria-hidden="true" />刪除…</DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>

            <p class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
              <span v-if="grouped" :title="`加入時間 ${m.createdAt}`">{{ localTime(m.createdAt) }}</span>
              <span v-else>{{ m.meetingDate }}</span>
              <span v-if="m.durationMs">{{ formatDurationLong(m.durationMs) }}</span>
              <span v-if="m.speakerCount" class="inline-flex items-center gap-1"><Users class="size-3" aria-hidden="true" />{{ m.speakerCount }} 位講者</span>
              <span :class="TONE[m.transcriptStatus]">{{ MEETING_STATUS_LABEL[m.transcriptStatus] }}</span>
              <span :class="TONE[m.summaryStatus]">{{ SUMMARY_STATUS_LABEL[m.summaryStatus] }}</span>
              <Badge v-for="t in m.tags" :key="t" variant="secondary" class="font-normal">{{ t }}</Badge>
            </p>

            <p v-if="m.hit && m.hit.source !== 'title'" class="text-xs text-foreground/80" :class="view === 'cards' ? 'line-clamp-3' : 'line-clamp-1'">
              <span class="mr-1.5 text-muted-foreground">
                {{ HIT_SOURCE_LABEL[m.hit.source] }}<template v-if="m.hit.startMs !== null"> {{ formatClock(m.hit.startMs) }}</template>
                <template v-if="m.hit.count > 1"> · 共 {{ m.hit.count }} 處</template>
              </span>
              <template v-for="(p, i) in highlightParts(m.hit.snippet, searched)" :key="i">
                <mark v-if="p.match" class="rounded-sm bg-primary/20 text-inherit">{{ p.text }}</mark><template v-else>{{ p.text }}</template>
              </template>
            </p>
            <p v-else-if="m.summaryPreview" class="text-xs text-muted-foreground" :class="view === 'cards' ? 'line-clamp-3' : 'line-clamp-1'">
              {{ m.summaryPreview }}
            </p>

            <div class="mt-auto flex flex-wrap gap-1 pt-1">
              <Button variant="ghost" size="sm" class="h-7 px-2 text-xs" as-child>
                <RouterLink :to="meetingRoute(m, 'transcript', searched)"><FileText class="size-3.5" aria-hidden="true" />查看逐字稿</RouterLink>
              </Button>
              <Button v-if="m.summaryStatus !== 'none'" variant="ghost" size="sm" class="h-7 px-2 text-xs" as-child>
                <RouterLink :to="meetingRoute(m, 'summary')"><Sparkles class="size-3.5" aria-hidden="true" />查看摘要</RouterLink>
              </Button>
              <Button v-if="canGenerateSummary(m)" variant="outline" size="sm" class="h-7 px-2 text-xs" as-child>
                <RouterLink :to="meetingRoute(m, 'summary')" :title="'在摘要分頁選擇模型與範本後產生'"><Sparkles class="size-3.5" aria-hidden="true" />產生摘要</RouterLink>
              </Button>
            </div>
          </li>
        </ul>
        </section>
      </template>
    </div>
    <ExportDialog :meeting-id="exportId" @close="exportId = null" />
    <AudioExportDialog :meeting-id="audioExportId" @close="audioExportId = null" />
    <MeetingEditDialog :meeting="editing" @saved="onSaved" @close="editing = null" />
    <TagsAddDialog :ids="tagIds" @saved="onSaved" @close="tagIds = []" />
    <MeetingDeleteDialog :ids="deleteIds" @deleted="onDeleted" @close="deleteIds = []" />
  </div>
</template>
