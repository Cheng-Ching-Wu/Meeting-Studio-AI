<script setup lang="ts">
// Rolling waveform of recent peaks (oldest on the left), drawn on a canvas.
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { meterPercent } from "@/lib/recording";
import { WAVE_POINTS } from "@/stores/recording";

const props = defineProps<{ points: number[]; label: string }>();
const canvas = ref<HTMLCanvasElement | null>(null);
let observer: ResizeObserver | null = null;

function draw() {
  const c = canvas.value;
  if (!c) return;
  const dpr = window.devicePixelRatio || 1;
  const w = c.clientWidth;
  const h = c.clientHeight;
  if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) {
    c.width = Math.round(w * dpr);
    c.height = Math.round(h * dpr);
  }
  const ctx = c.getContext("2d");
  if (!ctx) return;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  ctx.fillStyle = getComputedStyle(c).color;
  const step = w / WAVE_POINTS;
  const offset = WAVE_POINTS - props.points.length;
  const mid = h / 2;
  props.points.forEach((p, i) => {
    // The dB scale shows quiet speech, which a linear scale would flatten.
    const half = Math.max(0.5, (meterPercent(p) / 100) * mid);
    ctx.fillRect((offset + i) * step, mid - half, Math.max(1, step - 0.5), half * 2);
  });
}

watch(() => props.points, draw, { deep: true });
onMounted(() => {
  draw();
  observer = new ResizeObserver(draw);
  if (canvas.value) observer.observe(canvas.value);
});
onBeforeUnmount(() => observer?.disconnect());
</script>

<template>
  <canvas ref="canvas" class="h-14 w-full text-primary/80" role="img" :aria-label="`${label}最近 30 秒的波形`" />
</template>
