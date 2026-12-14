<script setup lang="ts">
// Search / replace and filters above the transcript (F-08).
import { computed, ref, watch } from "vue";
import { ChevronDown, ChevronUp, Filter as FilterIcon, Replace, Search, X } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
import { formatClockPrecise, parseClock } from "@/lib/format";
import { isFiltered, NO_FILTER, type Filter } from "@/lib/search";
import { speakerColor, speakerName } from "@/lib/transcript";
import type { Speaker } from "@/types/backend";

const props = defineProps<{
  speakers: Speaker[];
  /** Matches found, and the one selected (-1 for none). */
  matchCount: number;
  current: number;
  shown: number;
  total: number;
}>();
const query = defineModel<string>("query", { required: true });
const replacement = defineModel<string>("replacement", { required: true });
const filter = defineModel<Filter>("filter", { required: true });
const emit = defineEmits<{ next: []; prev: []; replaceOne: []; replaceAll: [] }>();

const replacing = ref(false);
const searchInput = ref<InstanceType<typeof Input> | null>(null);

function focus() {
  const el = (searchInput.value?.$el as HTMLInputElement | undefined) ?? null;
  el?.focus();
  el?.select();
}
defineExpose({ focus });

function onSearchKey(e: KeyboardEvent) {
  if (e.key === "Enter") {
    e.preventDefault();
    if (e.shiftKey) emit("prev");
    else emit("next");
  } else if (e.key === "Escape") {
    query.value = "";
  }
}

// Time range fields: kept as typed, applied when they read as a time.
const from = ref("");
const to = ref("");
watch(
  () => [filter.value.fromMs, filter.value.toMs] as const,
  ([a, b]) => {
    if (a === null) from.value = "";
    else if (parseClock(from.value) !== a) from.value = formatClockPrecise(a);
    if (b === null) to.value = "";
    else if (parseClock(to.value) !== b) to.value = formatClockPrecise(b);
  },
  { immediate: true },
);
const timeError = computed(() => {
  const bad = (t: string) => t.trim() !== "" && parseClock(t) === null;
  if (bad(from.value) || bad(to.value)) return "請用「分:秒」格式，例如 12:30";
  const a = parseClock(from.value);
  const b = parseClock(to.value);
  return from.value && to.value && a !== null && b !== null && b <= a ? "結束時間必須晚於開始時間" : null;
});
function applyTime() {
  if (timeError.value) return;
  filter.value = {
    ...filter.value,
    fromMs: from.value.trim() ? parseClock(from.value) : null,
    toMs: to.value.trim() ? parseClock(to.value) : null,
  };
}

function toggleSpeaker(id: string, on: boolean) {
  const set = new Set(filter.value.speakers);
  if (on) set.add(id);
  else set.delete(id);
  filter.value = { ...filter.value, speakers: [...set] };
}

const active = computed(() => isFiltered(filter.value));
</script>

<template>
  <div class="flex flex-col gap-2 border-b border-border px-8 py-2">
    <div class="flex flex-wrap items-center gap-2">
      <div class="relative w-64">
        <Search class="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" aria-hidden="true" />
        <Input
          ref="searchInput"
          v-model="query"
          class="h-8 pl-8 pr-7 text-sm"
          placeholder="搜尋逐字稿（Ctrl+F）"
          aria-label="搜尋逐字稿"
          @keydown="onSearchKey"
        />
        <button
          v-if="query"
          type="button"
          class="absolute right-1.5 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:text-foreground"
          aria-label="清除搜尋"
          @click="query = ''"
        >
          <X class="size-3.5" aria-hidden="true" />
        </button>
      </div>
      <span v-if="query" class="min-w-16 text-xs tabular-nums text-muted-foreground" role="status">
        {{ matchCount ? `${current + 1} / ${matchCount}` : "沒有結果" }}
      </span>
      <Button variant="ghost" size="icon" class="size-8" :disabled="!matchCount" aria-label="上一個（Shift+Enter）" @click="emit('prev')">
        <ChevronUp class="size-4" aria-hidden="true" />
      </Button>
      <Button variant="ghost" size="icon" class="size-8" :disabled="!matchCount" aria-label="下一個（Enter）" @click="emit('next')">
        <ChevronDown class="size-4" aria-hidden="true" />
      </Button>
      <Button variant="ghost" size="sm" :aria-pressed="replacing" :class="replacing ? 'bg-accent' : ''" @click="replacing = !replacing">
        <Replace class="size-4" aria-hidden="true" />取代
      </Button>

      <Popover>
        <PopoverTrigger as-child>
          <Button variant="ghost" size="sm" :class="active ? 'text-primary' : ''">
            <FilterIcon class="size-4" aria-hidden="true" />篩選<span v-if="active" class="sr-only">（已套用）</span>
          </Button>
        </PopoverTrigger>
        <PopoverContent align="start" class="flex w-72 flex-col gap-4">
          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">講者</legend>
            <label v-for="s in speakers" :key="s.id" class="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                class="accent-primary"
                :checked="filter.speakers.includes(s.id)"
                @change="toggleSpeaker(s.id, ($event.target as HTMLInputElement).checked)"
              />
              <span class="size-2 rounded-full" :style="{ backgroundColor: speakerColor(s.colorIndex) }" aria-hidden="true" />
              {{ speakerName(s) }}
            </label>
            <label class="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                class="accent-primary"
                :checked="filter.speakers.includes('')"
                @change="toggleSpeaker('', ($event.target as HTMLInputElement).checked)"
              />
              未指定講者
            </label>
            <p class="text-xs text-muted-foreground">都不勾選時顯示所有講者。</p>
          </fieldset>
          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-xs font-medium">時間範圍</legend>
            <div class="flex items-center gap-2">
              <Input v-model="from" class="h-8 font-mono text-sm tabular-nums" placeholder="開始" aria-label="開始時間" @change="applyTime" @keydown.enter="applyTime" />
              <span class="text-xs text-muted-foreground">到</span>
              <Input v-model="to" class="h-8 font-mono text-sm tabular-nums" placeholder="結束" aria-label="結束時間" @change="applyTime" @keydown.enter="applyTime" />
            </div>
            <p v-if="timeError" role="alert" class="text-xs text-destructive">{{ timeError }}</p>
          </fieldset>
          <div class="flex items-center justify-between gap-2">
            <Label for="matches-only" class="text-sm font-normal">只顯示有搜尋結果的段落</Label>
            <Switch id="matches-only" :model-value="filter.matchesOnly" @update:model-value="(v: boolean) => (filter = { ...filter, matchesOnly: v })" />
          </div>
          <Button variant="outline" size="sm" :disabled="!active" @click="filter = { ...NO_FILTER }">清除篩選</Button>
        </PopoverContent>
      </Popover>

      <span v-if="active" class="ml-auto text-xs text-muted-foreground">
        顯示 {{ shown }} / {{ total }} 段
        <button type="button" class="ml-1 underline underline-offset-2 hover:text-foreground" @click="filter = { ...NO_FILTER }">清除篩選</button>
      </span>
    </div>

    <div v-if="replacing" class="flex flex-wrap items-center gap-2">
      <Input v-model="replacement" class="h-8 w-64 text-sm" placeholder="取代為（可留空）" aria-label="取代為" />
      <Button variant="outline" size="sm" :disabled="!matchCount || current < 0" @click="emit('replaceOne')">取代</Button>
      <Button variant="outline" size="sm" :disabled="!matchCount" @click="emit('replaceAll')">
        全部取代{{ matchCount ? `（${matchCount} 處）` : "" }}
      </Button>
      <span class="text-xs text-muted-foreground">
        不分大小寫；只取代目前篩選範圍內看得到的段落，可用 Ctrl+Z 復原。
      </span>
    </div>
  </div>
</template>
