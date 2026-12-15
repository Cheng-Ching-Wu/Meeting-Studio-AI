<script setup lang="ts">
// Meeting audio player (F-09). The waveform comes from peaks computed by
// the app (never decoded here); the audio streams from the meetings folder
// through the asset protocol. Speaker turns tint the waveform.
//
// A meeting kept as tracks (`tracks`) shows one lane per file instead and
// plays them through TrackPlayback, one file at a time. Either way the page
// sees one timeline: seek, playRange and the time event are in meeting time.
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { convertFileSrc } from "@tauri-apps/api/core";
import WaveSurfer from "wavesurfer.js";
import RegionsPlugin from "wavesurfer.js/plugins/regions";
import { Pause, Play, Repeat, RotateCcw, RotateCw, Volume2, VolumeX, X, ZoomIn } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { formatClock, formatClockPrecise } from "@/lib/format";
import { TrackPlayback } from "@/lib/trackPlayback";
import { totalMs as tracksTotal, trackAt, trackLabel, type PlacedTrack } from "@/lib/tracks";
import { useSettingsStore } from "@/stores/settings";
import type { Peaks } from "@/types/backend";
import TrackLanes from "./TrackLanes.vue";

export interface PlayerSpan {
  startMs: number;
  endMs: number;
  /** CSS colour, e.g. var(--speaker-2). */
  color: string;
}

const props = defineProps<{
  /** Absolute path of the original audio. */
  path: string;
  /** Recognition copy (16 kHz WAV), tried when the original will not play. */
  fallbackPath?: string | null;
  peaks: Peaks | null;
  durationMs: number | null;
  spans: PlayerSpan[];
  referenceRange?: { startMs: number; endMs: number } | null;
  /** Where the files of a merged import meet: a line on the waveform each. */
  boundaries?: { ms: number; label: string }[];
  /** A meeting kept as tracks: one lane and one file each, played in turn. */
  tracks?: PlacedTrack[];
}>();

const emit = defineEmits<{ time: [ms: number]; playing: [playing: boolean] }>();

const RATES = ["0.75", "1", "1.25", "1.5", "1.75", "2"];
const SKIP_S = 5;

const container = ref<HTMLElement | null>(null);
const ws = shallowRef<WaveSurfer | null>(null);
let regions: ReturnType<typeof RegionsPlugin.create> | null = null;
const audio = new Audio();
audio.preload = "metadata";

// Fixed when mounted: a meeting does not change how its audio is kept.
const multi = !!props.tracks?.length;
let engine: TrackPlayback | null = null;
/** Tracks only: loads the next track ahead of the boundary. */
const spareAudio = multi ? new Audio() : null;
if (spareAudio) spareAudio.preload = "auto";
let frame = 0;

const playing = ref(false);
const currentMs = ref(0);
const totalMs = ref(multi ? tracksTotal(props.tracks!) : (props.durationMs ?? props.peaks?.durationMs ?? 0));
const rate = ref("1");
const volume = ref(1);
const muted = ref(false);
const zoom = ref(0);
const error = ref<string | null>(null);
/** Dragged on the waveform: a stretch to play on its own. */
const selection = ref<{ startMs: number; endMs: number } | null>(null);
const looping = ref(false);
const SELECTION_ID = "selection";
const REFERENCE_ID = "summary-reference";
let usedFallback = false;

const settings = useSettingsStore();

function cssVar(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || "#888";
}

/** "var(--speaker-3)" → its colour with transparency, for a tint. */
function tint(color: string, alpha = "40"): string {
  const m = /^var\((--[\w-]+)\)$/.exec(color);
  const hex = m?.[1] ? cssVar(m[1]) : color;
  return /^#[0-9a-f]{6}$/i.test(hex) ? `${hex}${alpha}` : hex;
}

function peaksData(): number[][] {
  const p = props.peaks;
  if (!p || !p.data.length) return [[0, 0]];
  return [p.data.map((v) => v / 255)];
}

function drawSpans() {
  if (!regions) return;
  regions.clearRegions();
  props.spans.forEach((s, i) => {
    regions!.addRegion({ id: `span-${i}`, start: s.startMs / 1000, end: s.endMs / 1000, color: tint(s.color), drag: false, resize: false });
  });
  drawBoundaries();
  drawSelection();
  drawReference();
}

function drawBoundaries() {
  if (!regions) return;
  const color = cssVar("--foreground");
  (props.boundaries ?? []).forEach((b, i) => {
    const label = document.createElement("span");
    label.textContent = b.label;
    Object.assign(label.style, { fontSize: "10px", lineHeight: "1", padding: "2px 4px", color, whiteSpace: "nowrap" });
    const region = regions!.addRegion({ id: `part-${i}`, start: b.ms / 1000, content: label, color, drag: false, resize: false });
    const element = region.element;
    if (element) {
      // A guide only: clicks and drags still reach the waveform below.
      Object.assign(element.style, { zIndex: "3", pointerEvents: "none", borderLeft: `1px dashed ${color}`, opacity: "0.7" });
      element.setAttribute("aria-hidden", "true");
    }
  });
}

function drawReference() {
  if (!regions || !ws.value?.getDuration()) return;
  regions.getRegions().find((region) => region.id === REFERENCE_ID)?.remove();
  const range = props.referenceRange;
  if (!range) return;

  const color = cssVar("--warning");
  const region = regions.addRegion({
    id: REFERENCE_ID,
    start: range.startMs / 1000,
    end: range.endMs / 1000,
    color: tint(color, "64"),
    drag: false,
    resize: false,
  });
  const element = region.element;
  if (element) {
    Object.assign(element.style, {
      zIndex: "5",
      minWidth: "4px",
      boxShadow: `inset 0 0 0 2px ${color}, inset 4px 0 0 ${color}`,
      pointerEvents: "none",
    });
    element.setAttribute("aria-hidden", "true");
  }
}

function seekReference() {
  const range = props.referenceRange;
  if (engine) {
    if (range) seek(range.startMs);
    return;
  }
  const w = ws.value;
  if (!w || !range) return;
  seek(range.startMs);
  const duration = w.getDuration();
  if (duration && container.value) {
    const position = (range.startMs / 1000 / duration) * w.getWrapper().scrollWidth;
    const width = container.value.clientWidth;
    if (position < w.getScroll() || position > w.getScroll() + width - 4) {
      w.setScroll(Math.max(0, position - width / 2));
    }
  }
}

function drawSelection() {
  if (!regions) return;
  regions.getRegions().find((r) => r.id === SELECTION_ID)?.remove();
  const sel = selection.value;
  if (!sel) return;
  const primary = cssVar("--primary");
  const r = regions.addRegion({
    id: SELECTION_ID,
    start: sel.startMs / 1000,
    end: sel.endMs / 1000,
    color: tint(primary, "59"),
    drag: true,
    resize: true,
  });
  // Above the speaker tints, with solid edges, so it reads as a selection.
  const el = r.element;
  if (el) {
    el.style.zIndex = "4";
    el.style.borderLeft = `2px solid ${primary}`;
    el.style.borderRight = `2px solid ${primary}`;
    el.style.borderTop = `2px solid ${primary}`;
    el.style.borderBottom = `2px solid ${primary}`;
    el.style.borderRadius = "3px";
    el.style.boxSizing = "border-box";
  }
}

function clearSelection() {
  selection.value = null;
  looping.value = false;
  drawSelection();
}

function select(range: { startMs: number; endMs: number }) {
  selection.value = range;
}

function playSelection() {
  const sel = selection.value;
  if (!sel) return;
  if (!looping.value) return playRange(sel.startMs, sel.endMs);
  // Looping plays on; leaving the selection jumps back (region-out).
  seek(sel.startMs, true);
}

function applyTheme() {
  ws.value?.setOptions({
    waveColor: cssVar("--muted-foreground"),
    progressColor: cssVar("--primary"),
    cursorColor: cssVar("--foreground"),
  });
  drawSpans();
}

async function load(path: string) {
  error.value = null;
  const duration = (props.durationMs ?? props.peaks?.durationMs ?? 0) / 1000 || undefined;
  try {
    await ws.value?.load(convertFileSrc(path), peaksData(), duration);
  } catch {
    /* reported by the media element's error event */
  }
}

/** Read the position every frame while playing, for a smooth playhead and exact stops. */
function follow() {
  cancelAnimationFrame(frame);
  if (!engine || !playing.value) return;
  engine.tick();
  frame = requestAnimationFrame(follow);
}

function mountTracks() {
  engine = new TrackPlayback(audio, convertFileSrc, {
    time(ms) {
      currentMs.value = Math.round(ms);
      emit("time", currentMs.value);
      // Looping: back to the start of the selection when playback passes its end.
      const sel = selection.value;
      if (looping.value && sel && playing.value && ms >= sel.endMs) engine?.seek(sel.startMs, true);
    },
    playing(p) {
      if (playing.value === p) return;
      playing.value = p;
      emit("playing", p);
      if (p) frame = requestAnimationFrame(follow);
    },
    track() {},
    error(message) {
      error.value = message;
    },
  }, spareAudio);
  engine.setRate(Number(rate.value));
  engine.setVolume(volume.value, muted.value);
  engine.setTracks(props.tracks!, props.fallbackPath ?? null);
  seekReference();
}

onMounted(() => {
  if (multi) return mountTracks();
  if (!container.value) return;
  const w = WaveSurfer.create({
    container: container.value,
    height: 72,
    media: audio,
    barWidth: 2,
    barGap: 1,
    barRadius: 1,
    cursorWidth: 1,
    // Click seeks; dragging selects a stretch (below).
    dragToSeek: false,
    autoScroll: true,
    autoCenter: true,
    hideScrollbar: false,
    normalize: true,
    waveColor: cssVar("--muted-foreground"),
    progressColor: cssVar("--primary"),
    cursorColor: cssVar("--foreground"),
  });
  regions = w.registerPlugin(RegionsPlugin.create());
  regions.enableDragSelection({ color: tint(cssVar("--primary"), "59") }, 5);
  regions.on("region-created", (r) => {
    if (r.id === SELECTION_ID || r.id === REFERENCE_ID || r.id.startsWith("span-") || r.id.startsWith("part-")) return;
    // A fresh drag: it replaces the selection, drawn as our own region.
    const startMs = Math.round(r.start * 1000);
    const endMs = Math.round(r.end * 1000);
    r.remove();
    if (endMs - startMs < 200) return;
    selection.value = { startMs, endMs };
    drawSelection();
  });
  regions.on("region-updated", (r) => {
    if (r.id === SELECTION_ID) selection.value = { startMs: Math.round(r.start * 1000), endMs: Math.round(r.end * 1000) };
  });
  // Loop: back to the start of the selection when playback passes its end.
  regions.on("region-out", (r) => {
    if (r.id === SELECTION_ID && looping.value) w.setTime(r.start);
  });
  w.on("ready", (d) => {
    if (d > 0) totalMs.value = Math.round(d * 1000);
    drawSpans();
    seekReference();
  });
  w.on("timeupdate", (t) => {
    currentMs.value = Math.round(t * 1000);
    emit("time", currentMs.value);
  });
  w.on("play", () => {
    playing.value = true;
    emit("playing", true);
  });
  w.on("pause", () => {
    playing.value = false;
    emit("playing", false);
  });
  audio.addEventListener("error", () => {
    if (!usedFallback && props.fallbackPath) {
      usedFallback = true;
      void load(props.fallbackPath);
      return;
    }
    error.value = "無法播放這個音訊檔。可能是格式不受支援或檔案已被移動；逐字稿仍可編輯。";
  });
  ws.value = w;
  void load(props.path);
});

onBeforeUnmount(() => {
  cancelAnimationFrame(frame);
  engine?.destroy();
  ws.value?.destroy();
  for (const el of spareAudio ? [audio, spareAudio] : [audio]) {
    el.removeAttribute("src");
    el.load();
  }
});

watch(() => [props.spans, props.boundaries], drawSpans);
watch(
  () => [props.tracks, props.fallbackPath] as const,
  ([tracks, fallback]) => {
    if (engine && tracks?.length) {
      engine.setTracks(tracks, fallback ?? null);
      totalMs.value = tracksTotal(tracks);
    }
  },
);
watch(() => props.referenceRange, () => {
  drawReference();
  seekReference();
});
watch(() => settings.resolvedTheme, () => requestAnimationFrame(applyTheme));
watch(rate, (r) => {
  engine?.setRate(Number(r));
  ws.value?.setPlaybackRate(Number(r), true);
});
watch([volume, muted], ([v, m]) => {
  engine?.setVolume(v, m);
  ws.value?.setVolume(v);
  ws.value?.setMuted(m);
});
// The lanes read `zoom` themselves.
watch(zoom, (z) => ws.value?.zoom(z));

function toggle() {
  if (engine) return engine.toggle();
  void ws.value?.playPause();
}

function skip(seconds: number) {
  if (engine) return engine.skip(seconds);
  ws.value?.skip(seconds);
}

/** Jump to a time (meeting time); keeps playing if it was. */
function seek(ms: number, play = false) {
  if (engine) return engine.seek(ms, play);
  const w = ws.value;
  if (!w) return;
  w.setTime(Math.max(0, ms / 1000));
  if (play && !w.isPlaying()) void w.play();
}

/** Play one stretch and stop at its end (segment playback), across tracks if need be. */
function playRange(startMs: number, endMs: number) {
  if (engine) return engine.playRange(startMs, endMs);
  void ws.value?.play(startMs / 1000, endMs / 1000);
}

function stepRate(dir: 1 | -1) {
  const i = RATES.indexOf(rate.value);
  rate.value = RATES[Math.min(RATES.length - 1, Math.max(0, i + dir))] ?? "1";
}

defineExpose({ toggle, skip, seek, playRange, stepRate, playing, currentMs });

const clock = computed(() => `${formatClock(currentMs.value)} / ${formatClock(totalMs.value)}`);
/** "音軌 2 · REC_0002.WAV 的 07:35": where the meeting time falls in the files. */
const trackClock = computed(() => {
  const t = props.tracks?.[trackAt(props.tracks, currentMs.value)];
  return t ? `${trackLabel(t)} · ${t.fileName} 的 ${formatClock(Math.max(0, currentMs.value - t.startMs))}` : null;
});
</script>

<template>
  <section aria-label="音訊播放器" class="flex flex-col gap-2">
    <TrackLanes
      v-if="multi"
      :tracks="tracks!"
      :peaks="peaks"
      :total-ms="totalMs"
      :current-ms="currentMs"
      :playing="playing"
      :spans="spans"
      :selection="selection"
      :reference-range="referenceRange"
      :zoom="zoom"
      @seek="(ms) => seek(ms)"
      @select="select"
    />
    <div v-else ref="container" class="min-h-[72px] w-full" />
    <p v-if="error" role="alert" class="text-xs text-destructive">{{ error }}</p>
    <p v-if="referenceRange" class="flex items-center gap-2 text-xs font-medium text-warning" role="status">
      <span class="h-2.5 w-1 rounded-sm bg-warning" aria-hidden="true" />
      引用音訊 <span class="font-mono tabular-nums">{{ formatClockPrecise(referenceRange.startMs) }}–{{ formatClockPrecise(referenceRange.endMs) }}</span>
    </p>
    <div v-if="selection" class="flex items-center gap-2 text-xs text-muted-foreground">
      <span class="font-mono tabular-nums">選取 {{ formatClock(selection.startMs) }}–{{ formatClock(selection.endMs) }}</span>
      <Button variant="outline" size="sm" class="h-7" @click="playSelection"><Play class="size-3.5" aria-hidden="true" />播放選區</Button>
      <Button
        variant="ghost"
        size="sm"
        class="h-7"
        :aria-pressed="looping"
        :class="looping ? 'bg-accent text-foreground' : ''"
        @click="looping = !looping"
      >
        <Repeat class="size-3.5" aria-hidden="true" />重複播放
      </Button>
      <Button variant="ghost" size="icon" class="size-7" aria-label="取消選取" @click="clearSelection"><X class="size-3.5" aria-hidden="true" /></Button>
    </div>
    <p v-else-if="!referenceRange" class="text-[11px] text-muted-foreground">
      <template v-if="multi">點音軌任何位置跳到該處，拖曳可選取一段來播放；點音軌名稱跳到那一軌開頭。播完一軌會自動接下一軌。</template>
      <template v-else>點波形跳到該處；在波形上拖曳可選取一段來播放。</template>
    </p>
    <div class="flex flex-wrap items-center gap-2">
      <Button size="icon" class="size-9" :aria-label="playing ? '暫停（空白鍵）' : '播放（空白鍵）'" @click="toggle">
        <Pause v-if="playing" class="size-4" aria-hidden="true" />
        <Play v-else class="size-4" aria-hidden="true" />
      </Button>
      <Button variant="ghost" size="icon" aria-label="倒轉 5 秒（←）" @click="skip(-SKIP_S)">
        <RotateCcw class="size-4" aria-hidden="true" />
      </Button>
      <Button variant="ghost" size="icon" aria-label="快轉 5 秒（→）" @click="skip(SKIP_S)">
        <RotateCw class="size-4" aria-hidden="true" />
      </Button>
      <span class="selectable font-mono text-xs tabular-nums text-muted-foreground" role="timer" aria-live="off">{{ clock }}</span>
      <span v-if="trackClock" class="selectable rounded bg-muted px-2 py-0.5 text-xs tabular-nums">{{ trackClock }}</span>

      <div class="ml-auto flex items-center gap-3">
        <label class="flex items-center gap-2 text-xs text-muted-foreground">
          <ZoomIn class="size-4" aria-hidden="true" />
          <span class="sr-only">縮放波形</span>
          <input v-model.number="zoom" type="range" min="0" max="100" step="5" class="w-24 accent-primary" />
        </label>
        <div class="flex items-center gap-1">
          <Button variant="ghost" size="icon" :aria-label="muted ? '取消靜音' : '靜音'" @click="muted = !muted">
            <VolumeX v-if="muted || volume === 0" class="size-4" aria-hidden="true" />
            <Volume2 v-else class="size-4" aria-hidden="true" />
          </Button>
          <input
            v-model.number="volume"
            type="range"
            min="0"
            max="1"
            step="0.05"
            aria-label="音量"
            class="w-20 accent-primary"
          />
        </div>
        <Select v-model="rate">
          <SelectTrigger size="sm" class="w-[84px]" aria-label="播放速度（+ / -）">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem v-for="r in RATES" :key="r" :value="r">{{ r }}×</SelectItem>
          </SelectContent>
        </Select>
      </div>
    </div>
  </section>
</template>
