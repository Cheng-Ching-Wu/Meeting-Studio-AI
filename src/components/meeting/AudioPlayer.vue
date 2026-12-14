<script setup lang="ts">
// Meeting audio player (F-09). The waveform comes from peaks computed by
// the app (never decoded here); the audio streams from the meetings folder
// through the asset protocol. Speaker turns tint the waveform.
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { convertFileSrc } from "@tauri-apps/api/core";
import WaveSurfer from "wavesurfer.js";
import RegionsPlugin from "wavesurfer.js/plugins/regions";
import { Pause, Play, RotateCcw, RotateCw, Volume2, VolumeX, ZoomIn } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { formatClock } from "@/lib/format";
import { useSettingsStore } from "@/stores/settings";
import type { Peaks } from "@/types/backend";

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
}>();

const emit = defineEmits<{ time: [ms: number]; playing: [playing: boolean] }>();

const RATES = ["0.75", "1", "1.25", "1.5", "1.75", "2"];
const SKIP_S = 5;

const container = ref<HTMLElement | null>(null);
const ws = shallowRef<WaveSurfer | null>(null);
let regions: ReturnType<typeof RegionsPlugin.create> | null = null;
const audio = new Audio();
audio.preload = "metadata";

const playing = ref(false);
const currentMs = ref(0);
const totalMs = ref(props.durationMs ?? props.peaks?.durationMs ?? 0);
const rate = ref("1");
const volume = ref(1);
const muted = ref(false);
const zoom = ref(0);
const error = ref<string | null>(null);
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
  for (const s of props.spans) {
    regions.addRegion({ start: s.startMs / 1000, end: s.endMs / 1000, color: tint(s.color), drag: false, resize: false });
  }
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

onMounted(() => {
  if (!container.value) return;
  const w = WaveSurfer.create({
    container: container.value,
    height: 72,
    media: audio,
    barWidth: 2,
    barGap: 1,
    barRadius: 1,
    cursorWidth: 1,
    dragToSeek: true,
    autoScroll: true,
    autoCenter: true,
    hideScrollbar: false,
    normalize: true,
    waveColor: cssVar("--muted-foreground"),
    progressColor: cssVar("--primary"),
    cursorColor: cssVar("--foreground"),
  });
  regions = w.registerPlugin(RegionsPlugin.create());
  w.on("ready", (d) => {
    if (d > 0) totalMs.value = Math.round(d * 1000);
    drawSpans();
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
  ws.value?.destroy();
  audio.removeAttribute("src");
  audio.load();
});

watch(() => props.spans, drawSpans);
watch(() => settings.resolvedTheme, () => requestAnimationFrame(applyTheme));
watch(rate, (r) => ws.value?.setPlaybackRate(Number(r), true));
watch([volume, muted], ([v, m]) => {
  ws.value?.setVolume(v);
  ws.value?.setMuted(m);
});
watch(zoom, (z) => ws.value?.zoom(z));

function toggle() {
  void ws.value?.playPause();
}

function skip(seconds: number) {
  ws.value?.skip(seconds);
}

/** Jump to a time; keeps playing if it was. */
function seek(ms: number, play = false) {
  const w = ws.value;
  if (!w) return;
  w.setTime(Math.max(0, ms / 1000));
  if (play && !w.isPlaying()) void w.play();
}

/** Play one stretch and stop at its end (segment playback). */
function playRange(startMs: number, endMs: number) {
  void ws.value?.play(startMs / 1000, endMs / 1000);
}

function stepRate(dir: 1 | -1) {
  const i = RATES.indexOf(rate.value);
  rate.value = RATES[Math.min(RATES.length - 1, Math.max(0, i + dir))] ?? "1";
}

defineExpose({ toggle, skip, seek, playRange, stepRate, playing, currentMs });

const clock = computed(() => `${formatClock(currentMs.value)} / ${formatClock(totalMs.value)}`);
</script>

<template>
  <section aria-label="音訊播放器" class="flex flex-col gap-2">
    <div ref="container" class="min-h-[72px] w-full" />
    <p v-if="error" role="alert" class="text-xs text-destructive">{{ error }}</p>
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
