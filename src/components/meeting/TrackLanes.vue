<script setup lang="ts">
// The multi-track view (docs/MULTI_FILE_IMPORT_PLAN.md §5.1, design board 3):
// a shared time ruler, one lane per track with its waveform where it sits on
// the meeting's timeline, a header per track that jumps to its start, and
// one playhead through every lane. Click seeks; dragging selects a stretch,
// and the selection's edges or middle drag to adjust or move it.
// Everything here is in meeting time; the player maps it to files.
import { computed, nextTick, ref, watch } from "vue";
import { formatClock } from "@/lib/format";
import { dragRange, type DragMode } from "@/lib/selection";
import { slicePeaks, trackAt, trackLabel, type PlacedTrack } from "@/lib/tracks";
import type { Peaks } from "@/types/backend";
import type { PlayerSpan } from "./AudioPlayer.vue";
import TrackWave from "./TrackWave.vue";

const props = defineProps<{
  tracks: PlacedTrack[];
  peaks: Peaks | null;
  totalMs: number;
  currentMs: number;
  playing: boolean;
  spans: PlayerSpan[];
  selection: { startMs: number; endMs: number } | null;
  referenceRange?: { startMs: number; endMs: number } | null;
  /** 0–100, as the zoom slider gives it: how much wider than the box. */
  zoom: number;
}>();

const emit = defineEmits<{
  seek: [ms: number];
  select: [range: { startMs: number; endMs: number }];
}>();

const LANE_PX = 58;
const DRAG_PX = 5;
const MIN_SELECTION_MS = 200;

const scroller = ref<HTMLElement | null>(null);
const content = ref<HTMLElement | null>(null);

const total = computed(() => Math.max(1, props.totalMs));
const pct = (ms: number) => `${(Math.min(Math.max(ms, 0), total.value) / total.value) * 100}%`;
const widthPct = (from: number, to: number) => `${(Math.max(0, Math.min(to, total.value) - Math.max(from, 0)) / total.value) * 100}%`;

/** Zoom 0 fits the box; 100 is twenty times wider. */
const scale = computed(() => 1 + (props.zoom / 100) * 19);
const peakMax = computed(() => (props.peaks?.data.length ? Math.max(...props.peaks.data) : 1));
const current = computed(() => trackAt(props.tracks, props.currentMs));

const lanes = computed(() =>
  props.tracks.map((t) => ({
    t,
    data: slicePeaks(props.peaks, t),
    played: t.endMs <= t.startMs ? 0 : Math.min(1, Math.max(0, (props.currentMs - t.startMs) / (t.endMs - t.startMs))),
    range: `${formatClock(t.startMs)} – ${formatClock(t.endMs)} · 長 ${formatClock(t.endMs - t.startMs)}`,
    // Speaker turns inside this track, placed within its clip.
    spans: props.spans.flatMap((s) => {
      const from = Math.max(s.startMs, t.startMs);
      const to = Math.min(s.endMs, t.endMs);
      const length = Math.max(1, t.endMs - t.startMs);
      return to > from ? [{ left: `${((from - t.startMs) / length) * 100}%`, width: `${((to - from) / length) * 100}%`, color: s.color }] : [];
    }),
  })),
);

/** About eight labels across the visible width. */
const ticks = computed(() => {
  const visibleMs = total.value / scale.value;
  const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1200, 1800, 3600, 7200].map((s) => s * 1000);
  const step = steps.find((s) => visibleMs / s <= 8) ?? steps[steps.length - 1]!;
  const out: { ms: number; label: string }[] = [];
  for (let ms = 0; ms <= total.value - step / 2; ms += step) out.push({ ms, label: formatClock(ms) });
  return out;
});

function msAt(clientX: number): number {
  const rect = content.value?.getBoundingClientRect();
  if (!rect || rect.width <= 0) return 0;
  return Math.round(Math.min(1, Math.max(0, (clientX - rect.left) / rect.width)) * total.value);
}

// Click seeks; a drag past a few pixels selects instead. Pressing on the
// selection's edge or middle (data-drag) adjusts or moves it.
let press: { x: number; ms: number; id: number; mode: DragMode } | null = null;
const dragging = ref<{ startMs: number; endMs: number } | null>(null);

function onDown(e: PointerEvent) {
  if (e.button !== 0) return;
  const handle = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-drag]")?.dataset.drag as DragMode | undefined;
  press = { x: e.clientX, ms: msAt(e.clientX), id: e.pointerId, mode: props.selection && handle ? handle : "new" };
  (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
}

function onMove(e: PointerEvent) {
  if (!press || e.pointerId !== press.id) return;
  if (!dragging.value && Math.abs(e.clientX - press.x) < DRAG_PX) return;
  dragging.value = dragRange(press.mode, props.selection, press.ms, msAt(e.clientX), total.value);
}

function onUp(e: PointerEvent) {
  if (!press || e.pointerId !== press.id) return;
  const drag = dragging.value;
  // A click, on the selection too, seeks; a too-short drag leaves the selection as it was.
  if (!drag) emit("seek", press.ms);
  else if (drag.endMs - drag.startMs >= MIN_SELECTION_MS) emit("select", drag);
  press = null;
  dragging.value = null;
}

function onCancel() {
  press = null;
  dragging.value = null;
}

const shownSelection = computed(() => dragging.value ?? props.selection);

/** Bring a time into view when zoomed in (playback, a citation). */
function reveal(ms: number, center = false) {
  const box = scroller.value;
  const inner = content.value;
  if (!box || !inner || scale.value <= 1) return;
  const x = (ms / total.value) * inner.scrollWidth;
  if (center || x < box.scrollLeft || x > box.scrollLeft + box.clientWidth - 8) {
    box.scrollLeft = Math.max(0, x - box.clientWidth / 2);
  }
}

watch(
  () => props.currentMs,
  (ms) => {
    if (props.playing) reveal(ms);
  },
);
watch(
  () => props.referenceRange,
  (r) => {
    if (r) void nextTick(() => reveal(r.startMs, true));
  },
);
watch(scale, () => void nextTick(() => reveal(props.currentMs, true)));

defineExpose({ reveal });
</script>

<template>
  <div class="grid grid-cols-[13.75rem_minmax(0,1fr)] gap-x-3">
    <!-- Headers: they stay put while the lanes scroll. -->
    <div class="flex flex-col gap-1.5">
      <span class="flex h-[18px] items-end text-xs text-muted-foreground">音軌</span>
      <button
        v-for="{ t, range } in lanes"
        :key="t.path"
        type="button"
        class="flex items-stretch gap-2.5 rounded-md border px-2.5 py-1.5 text-left hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
        :class="t.index === current ? 'border-primary bg-accent/60' : 'border-transparent bg-muted/40'"
        :style="{ height: `${LANE_PX}px` }"
        :aria-label="`跳到${trackLabel(t)}開頭（${t.fileName}，${range}）`"
        :aria-current="t.index === current ? 'true' : undefined"
        @click="emit('seek', t.startMs)"
      >
        <span class="w-1 shrink-0 rounded-sm" :style="{ backgroundColor: t.color }" aria-hidden="true" />
        <span class="flex min-w-0 flex-col justify-center gap-0.5">
          <span class="text-xs font-semibold" :style="{ color: t.color }">{{ trackLabel(t) }}</span>
          <span class="truncate font-mono text-xs">{{ t.fileName }}</span>
          <span class="truncate text-[11px] text-muted-foreground">{{ range }}</span>
        </span>
      </button>
    </div>

    <div ref="scroller" class="min-w-0 overflow-x-auto overflow-y-hidden">
      <div
        ref="content"
        class="relative flex cursor-text touch-none select-none flex-col gap-1.5"
        :style="{ width: `${scale * 100}%` }"
        @pointerdown="onDown"
        @pointermove="onMove"
        @pointerup="onUp"
        @pointercancel="onCancel"
      >
        <div class="relative h-[18px] border-b border-border" aria-hidden="true">
          <span
            v-for="k in ticks"
            :key="k.ms"
            class="absolute bottom-0.5 whitespace-nowrap pl-1 font-mono text-[11px] tabular-nums text-muted-foreground"
            :style="{ left: pct(k.ms) }"
            >{{ k.label }}</span
          >
        </div>
        <div v-for="{ t, data, played, spans } in lanes" :key="t.path" class="relative rounded-md bg-muted/30" :style="{ height: `${LANE_PX}px` }">
          <div
            class="absolute inset-y-1 overflow-hidden rounded-[5px] border"
            :style="{
              left: pct(t.startMs),
              width: widthPct(t.startMs, t.endMs),
              color: t.color,
              borderColor: t.index === current ? t.color : `color-mix(in srgb, ${t.color} 40%, transparent)`,
              backgroundColor: `color-mix(in srgb, ${t.color} 12%, transparent)`,
            }"
          >
            <!-- Speaker turns tint the lane, as on the single waveform. -->
            <div
              v-for="(s, i) in spans"
              :key="i"
              class="absolute inset-y-0"
              :style="{ left: s.left, width: s.width, backgroundColor: `color-mix(in srgb, ${s.color} 18%, transparent)` }"
              aria-hidden="true"
            />
            <div class="absolute inset-x-1 inset-y-0 opacity-40"><TrackWave :data="data" :max="peakMax" /></div>
            <div class="absolute inset-y-0 left-1 overflow-hidden" :style="{ width: `calc((100% - 0.5rem) * ${played})` }">
              <div class="h-full" :style="{ width: `calc(100% / ${Math.max(played, 0.0001)})` }"><TrackWave :data="data" :max="peakMax" /></div>
            </div>
          </div>
        </div>

        <!-- Overlays across every lane, below the ruler. -->
        <div
          v-if="referenceRange"
          class="pointer-events-none absolute bottom-0 top-[24px] z-[5] min-w-1 rounded-sm"
          :style="{
            left: pct(referenceRange.startMs),
            width: widthPct(referenceRange.startMs, referenceRange.endMs),
            backgroundColor: 'color-mix(in srgb, var(--warning) 30%, transparent)',
            boxShadow: 'inset 0 0 0 2px var(--warning), inset 4px 0 0 var(--warning)',
          }"
          aria-hidden="true"
        />
        <div
          v-if="shownSelection"
          data-drag="move"
          class="absolute bottom-0 top-[24px] z-[4] box-border cursor-grab rounded-[3px] border-2 border-primary active:cursor-grabbing"
          :style="{
            left: pct(shownSelection.startMs),
            width: widthPct(shownSelection.startMs, shownSelection.endMs),
            backgroundColor: 'color-mix(in srgb, var(--primary) 30%, transparent)',
          }"
          aria-hidden="true"
        >
          <span data-drag="start" class="absolute inset-y-0 -left-1.5 w-3 cursor-ew-resize" />
          <span data-drag="end" class="absolute inset-y-0 -right-1.5 w-3 cursor-ew-resize" />
        </div>
        <div class="pointer-events-none absolute -bottom-1 top-0 z-[6] w-0.5 -translate-x-px bg-foreground" :style="{ left: pct(currentMs) }" aria-hidden="true" />
      </div>
    </div>
  </div>
</template>
