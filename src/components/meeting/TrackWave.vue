<script setup lang="ts">
// One track's waveform bars on a canvas, filling its box. The colour is the
// box's CSS `color`, so theme changes and var(--…) colours just work.
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useSettingsStore } from "@/stores/settings";

const props = defineProps<{
  /** Loudest sample per bucket, 0–255. */
  data: number[];
  /** Loudest bucket of the whole meeting, so tracks compare. */
  max: number;
}>();

const canvas = ref<HTMLCanvasElement | null>(null);
const settings = useSettingsStore();
let observer: ResizeObserver | null = null;

function draw() {
  const el = canvas.value;
  const ctx = el?.getContext("2d");
  if (!el || !ctx) return;
  const ratio = window.devicePixelRatio || 1;
  const width = el.clientWidth;
  const height = el.clientHeight;
  el.width = Math.max(1, Math.round(width * ratio));
  el.height = Math.max(1, Math.round(height * ratio));
  ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
  ctx.clearRect(0, 0, width, height);
  if (!props.data.length || width <= 0) return;
  ctx.fillStyle = getComputedStyle(el).color;
  const bar = 2;
  const gap = 1;
  const count = Math.max(1, Math.floor(width / (bar + gap)));
  const per = props.data.length / count;
  const max = Math.max(1, props.max);
  for (let i = 0; i < count; i++) {
    let peak = 0;
    const end = Math.min(props.data.length, Math.ceil((i + 1) * per));
    for (let j = Math.floor(i * per); j < end; j++) peak = Math.max(peak, props.data[j]!);
    const h = Math.max(1, (peak / max) * (height - 2));
    ctx.fillRect(i * (bar + gap), (height - h) / 2, bar, h);
  }
}

onMounted(() => {
  observer = new ResizeObserver(() => draw());
  if (canvas.value) observer.observe(canvas.value);
  draw();
});
onBeforeUnmount(() => observer?.disconnect());
watch(() => [props.data, props.max], draw);
watch(() => settings.resolvedTheme, () => requestAnimationFrame(draw));
</script>

<template>
  <canvas ref="canvas" class="block size-full" aria-hidden="true" />
</template>
