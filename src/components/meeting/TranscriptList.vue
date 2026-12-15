<script setup lang="ts">
// The transcript as a virtual list (F-08): two-hour meetings have
// 1,000–2,000 segments, so only the rows on screen are rendered.
import { computed, nextTick, ref } from "vue";
import { useVirtualizer } from "@tanstack/vue-virtual";
import { Clock, Combine, MoreHorizontal, PencilLine, Play, Plus, RefreshCw, Scissors, Trash2, Undo2 } from "@lucide/vue";
import { Badge } from "@/components/ui/badge";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { formatClock } from "@/lib/format";
import { highlightParts, type Match } from "@/lib/search";
import { trackLabel, type PlacedTrack } from "@/lib/tracks";
import { displayText, recognisedText, segmentHint, speakerColor, speakerName } from "@/lib/transcript";
import type { AudioPart, Segment, Speaker } from "@/types/backend";

const props = defineProps<{
  segments: Segment[];
  speakers: Map<string, Speaker>;
  /** Index of the segment playing, -1 when none. */
  activeIndex: number;
  /** Search matches by segment, and the selected one's index (-1 for none). */
  matches?: Map<string, (Match & { index: number })[]>;
  currentMatch?: number;
  /** Merged-import file dividers to show above segments, by segment id. */
  dividers?: Map<string, AudioPart[]>;
  /** A meeting kept as tracks: the track of each segment, by segment id. */
  tracks?: Map<string, PlacedTrack>;
}>();

const emit = defineEmits<{
  seek: [segment: Segment];
  playSegment: [segment: Segment];
  commit: [segment: Segment, text: string];
  revert: [segment: Segment];
  setSpeaker: [segment: Segment, speakerId: string | null];
  retranscribe: [segment: Segment];
  /** Split at `caret` in `text` (what the editor holds). */
  split: [segment: Segment, text: string, caret: number];
  mergeNext: [segment: Segment];
  addAfter: [segment: Segment];
  retime: [segment: Segment];
  remove: [segment: Segment];
  /** The user scrolled the list themselves: stop following playback for a while. */
  userScroll: [];
}>();

function partLabel(p: AudioPart): string {
  return `第 ${p.partIndex} 段，${p.fileName}，從 ${formatClock(p.offsetMs ?? 0)} 開始`;
}

const speakerList = computed(() => [...props.speakers.values()]);

const scroller = ref<HTMLElement | null>(null);
const virtualizer = useVirtualizer(
  computed(() => ({
    count: props.segments.length,
    getScrollElement: () => scroller.value,
    estimateSize: () => 76,
    overscan: 10,
    getItemKey: (i: number) => props.segments[i]?.id ?? i,
  })),
);
const rows = computed(() =>
  virtualizer.value.getVirtualItems().flatMap((row) => {
    const s = props.segments[row.index];
    return s ? [{ row, s }] : [];
  }),
);
const totalSize = computed(() => virtualizer.value.getTotalSize());

function measure(el: unknown) {
  if (el instanceof Element) virtualizer.value.measureElement(el);
}

const editingId = ref<string | null>(null);
const draft = ref("");

async function startEdit(s: Segment) {
  editingId.value = s.id;
  draft.value = displayText(s);
  await nextTick();
  const el = scroller.value?.querySelector<HTMLTextAreaElement>(`[data-edit="${s.id}"]`);
  el?.focus();
  el?.setSelectionRange(el.value.length, el.value.length);
}

function finishEdit(s: Segment, save: boolean) {
  if (editingId.value !== s.id) return;
  editingId.value = null;
  if (save && draft.value.trim() !== displayText(s).trim()) emit("commit", s, draft.value);
}

function onEditKey(e: KeyboardEvent, s: Segment) {
  if (e.key === "Enter" && e.altKey) {
    e.preventDefault();
    const el = e.target as HTMLTextAreaElement;
    const caret = el.selectionStart;
    // Both sides need text; otherwise keep editing.
    if (!el.value.slice(0, caret).trim() || !el.value.slice(caret).trim()) return;
    // Leave the editor without saving: the split carries the typed text.
    editingId.value = null;
    emit("split", s, el.value, caret);
  } else if (e.key === "Escape") {
    e.preventDefault();
    finishEdit(s, false);
  } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
    e.preventDefault();
    finishEdit(s, true);
  }
}

/** Keep the playing segment in view (the page decides when). */
function reveal(index: number) {
  if (index < 0 || editingId.value) return;
  virtualizer.value.scrollToIndex(index, { align: "center" });
}

/** Open the editor on a segment (e.g. one just added). */
function edit(segmentId: string) {
  const s = props.segments.find((x) => x.id === segmentId);
  if (s) void startEdit(s);
}

defineExpose({ reveal, edit, editing: computed(() => editingId.value !== null) });
</script>

<template>
  <div
    ref="scroller"
    class="min-h-0 flex-1 overflow-auto"
    role="list"
    aria-label="逐字稿段落"
    @wheel.passive="emit('userScroll')"
    @touchmove.passive="emit('userScroll')"
  >
    <div class="relative w-full" :style="{ height: `${totalSize}px` }">
      <div
        v-for="{ row, s } in rows"
        :key="String(row.key)"
        :ref="measure"
        :data-index="row.index"
        role="listitem"
        class="absolute left-0 top-0 w-full px-8"
        :style="{ transform: `translateY(${row.start}px)` }"
      >
          <div
            v-for="p in dividers?.get(s.id) ?? []"
            :key="`part-${p.partIndex}`"
            role="separator"
            :aria-label="partLabel(p)"
            class="flex items-center gap-3 pb-2 pt-4 text-xs text-muted-foreground"
          >
            <span class="h-px flex-1 bg-border" aria-hidden="true" />
            <span class="min-w-0 truncate" aria-hidden="true">
              <span class="font-medium text-foreground">第 {{ p.partIndex }} 段</span>
              · {{ p.fileName }} · 從 <span class="font-mono tabular-nums">{{ formatClock(p.offsetMs ?? 0) }}</span> 開始
            </span>
            <span class="h-px flex-1 bg-border" aria-hidden="true" />
          </div>
          <article
            class="group flex gap-4 border-b border-border py-3"
            :class="row.index === activeIndex ? 'bg-accent/60' : ''"
            :aria-current="row.index === activeIndex ? 'true' : undefined"
          >
            <div class="flex w-28 shrink-0 flex-col items-start gap-1 pt-0.5">
              <button
                type="button"
                class="rounded font-mono text-xs tabular-nums text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
                :aria-label="`跳到 ${formatClock(s.startMs)}`"
                @click="emit('seek', s)"
              >
                {{ formatClock(s.startMs) }}
              </button>
              <span
                v-if="tracks?.get(s.id)"
                class="rounded border px-1.5 text-[11px] leading-4"
                :style="{ color: tracks.get(s.id)!.color, borderColor: tracks.get(s.id)!.color }"
                :title="tracks.get(s.id)!.fileName"
                >軌 {{ tracks.get(s.id)!.partIndex }}<span class="sr-only">（{{ trackLabel(tracks.get(s.id)!) }}，{{ tracks.get(s.id)!.fileName }}）</span></span
              >
              <DropdownMenu>
                <DropdownMenuTrigger as-child>
                  <button
                    type="button"
                    class="-ml-1 flex max-w-full items-center gap-1.5 rounded px-1 text-xs font-medium hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
                    :aria-label="`講者：${s.speakerId ? speakerName(speakers.get(s.speakerId)) : '未指定'}，按一下更換`"
                  >
                    <span
                      class="size-2 shrink-0 rounded-full"
                      :style="{ backgroundColor: speakerColor(s.speakerId ? speakers.get(s.speakerId)?.colorIndex : null) }"
                      aria-hidden="true"
                    />
                    <span class="truncate">{{ s.speakerId ? speakerName(speakers.get(s.speakerId)) : "未指定講者" }}</span>
                  </button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" class="w-48">
                  <DropdownMenuLabel class="text-xs">這一段的講者</DropdownMenuLabel>
                  <DropdownMenuItem
                    v-for="sp in speakerList"
                    :key="sp.id"
                    :disabled="sp.id === s.speakerId"
                    @select="emit('setSpeaker', s, sp.id)"
                  >
                    <span class="size-2 rounded-full" :style="{ backgroundColor: speakerColor(sp.colorIndex) }" aria-hidden="true" />
                    {{ speakerName(sp) }}
                  </DropdownMenuItem>
                  <template v-if="s.speakerId">
                    <DropdownMenuSeparator />
                    <DropdownMenuItem @select="emit('setSpeaker', s, null)">不指定講者</DropdownMenuItem>
                  </template>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>

            <div class="min-w-0 flex-1">
              <Textarea
                v-if="editingId === s.id"
                v-model="draft"
                :data-edit="s.id"
                class="min-h-0 resize-none text-sm leading-relaxed [field-sizing:content]"
                aria-label="編輯段落文字（Ctrl+Enter 儲存，Esc 取消）"
                @keydown="onEditKey($event, s)"
                @blur="finishEdit(s, true)"
              />
              <p v-if="editingId === s.id" class="mt-1 text-[11px] text-muted-foreground">
                Ctrl+Enter 儲存 · Esc 取消 · Alt+Enter 從游標處拆成兩段
              </p>
              <p
                v-else
                class="selectable cursor-text whitespace-pre-wrap text-sm leading-relaxed"
                :class="!displayText(s) ? 'italic text-muted-foreground' : ''"
                @dblclick="startEdit(s)"
              >
<template v-if="displayText(s)"
                  ><template v-for="(p, k) in highlightParts(displayText(s), matches?.get(s.id))" :key="k"
                    ><mark
                      v-if="p.match >= 0"
                      :data-match="p.match"
                      class="rounded-sm text-foreground"
                      :class="p.match === currentMatch ? 'bg-primary/35 ring-1 ring-primary' : 'bg-warning/25'"
                      >{{ p.text }}</mark
                    ><template v-else>{{ p.text }}</template></template
                  ></template
                ><template v-else>{{
                  s.flags?.possibleMissed ? "（這段有聲音，但沒有辨識出文字。可播放確認後手動輸入）" : "（空白段落，雙擊輸入文字）"
                }}</template>
              </p>
              <div class="mt-1 flex flex-wrap items-center gap-1.5">
                <Badge
                  v-if="segmentHint(s)"
                  variant="outline"
                  :class="segmentHint(s)!.tone === 'warning' ? 'border-warning/50 text-warning' : 'text-muted-foreground'"
                >
                  {{ segmentHint(s)!.label }}
                </Badge>
                <Button
                  v-if="s.flags?.possibleMissed && !s.editedText"
                  variant="link"
                  size="sm"
                  class="h-auto px-1 py-0 text-xs"
                  @click="emit('retranscribe', s)"
                >
                  重新辨識
                </Button>
                <Badge v-if="s.isOverlap" variant="outline" class="text-muted-foreground">多人同時說話</Badge>
                <Tooltip v-if="s.isEdited">
                  <TooltipTrigger as-child>
                    <Badge variant="outline" class="text-muted-foreground">已修改</Badge>
                  </TooltipTrigger>
                  <TooltipContent class="max-w-sm">
                    <span class="selectable">辨識結果：{{ recognisedText(s) || "（無）" }}</span>
                  </TooltipContent>
                </Tooltip>
              </div>
            </div>

            <div class="flex shrink-0 items-start gap-0.5 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
              <Button variant="ghost" size="icon" class="size-7" aria-label="播放這一段" @click="emit('playSegment', s)">
                <Play class="size-3.5" aria-hidden="true" />
              </Button>
              <Button variant="ghost" size="icon" class="size-7" aria-label="編輯這一段" @click="startEdit(s)">
                <PencilLine class="size-3.5" aria-hidden="true" />
              </Button>
              <Button variant="ghost" size="icon" class="size-7" aria-label="重新辨識這一段" @click="emit('retranscribe', s)">
                <RefreshCw class="size-3.5" aria-hidden="true" />
              </Button>
              <Button
                v-if="s.isEdited"
                variant="ghost"
                size="icon"
                class="size-7"
                aria-label="還原為辨識結果"
                @click="emit('revert', s)"
              >
                <Undo2 class="size-3.5" aria-hidden="true" />
              </Button>
              <DropdownMenu>
                <DropdownMenuTrigger as-child>
                  <Button variant="ghost" size="icon" class="size-7" aria-label="更多段落操作">
                    <MoreHorizontal class="size-3.5" aria-hidden="true" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" class="w-48">
                  <DropdownMenuItem :disabled="!displayText(s)" @select="startEdit(s)">
                    <Scissors class="size-4" aria-hidden="true" />拆分段落…
                  </DropdownMenuItem>
                  <DropdownMenuItem :disabled="row.index === segments.length - 1" @select="emit('mergeNext', s)">
                    <Combine class="size-4" aria-hidden="true" />與下一段合併
                  </DropdownMenuItem>
                  <DropdownMenuItem @select="emit('addAfter', s)">
                    <Plus class="size-4" aria-hidden="true" />在下方新增段落
                  </DropdownMenuItem>
                  <DropdownMenuItem @select="emit('retime', s)">
                    <Clock class="size-4" aria-hidden="true" />修改時間…
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem variant="destructive" @select="emit('remove', s)">
                    <Trash2 class="size-4" aria-hidden="true" />刪除段落
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
          </article>
      </div>
    </div>
  </div>
</template>
