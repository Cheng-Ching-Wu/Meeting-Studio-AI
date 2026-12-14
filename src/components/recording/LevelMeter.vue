<script setup lang="ts">
// Horizontal dBFS meter: RMS as the bar, peak as a tick, red when clipping.
import { computed } from "vue";
import { CLIP_LEVEL, meterPercent, toDb } from "@/lib/recording";

const props = defineProps<{ peak: number; rms: number; label: string; disabled?: boolean }>();

const rmsPct = computed(() => meterPercent(props.rms));
const peakPct = computed(() => meterPercent(props.peak));
const clipping = computed(() => props.peak >= CLIP_LEVEL);
const barClass = computed(() => (clipping.value ? "bg-destructive" : peakPct.value > 85 ? "bg-warning" : "bg-success"));
const db = computed(() => {
  const v = toDb(props.peak);
  return Number.isFinite(v) && v > -60 ? `${v.toFixed(0)} dB` : "—";
});
</script>

<template>
  <div class="flex items-center gap-2" :class="disabled ? 'opacity-40' : ''">
    <div
      class="relative h-2.5 flex-1 overflow-hidden rounded-full bg-muted"
      role="meter"
      :aria-label="label"
      aria-valuemin="-60"
      aria-valuemax="0"
      :aria-valuenow="Math.round(Math.max(-60, toDb(peak)))"
    >
      <div class="absolute inset-y-0 left-0 transition-[width] duration-75" :class="barClass" :style="{ width: `${rmsPct}%` }" />
      <div
        v-if="peakPct > 0"
        class="absolute inset-y-0 w-0.5 bg-foreground/70"
        :style="{ left: `calc(${peakPct}% - 2px)` }"
      />
    </div>
    <span class="w-14 text-right font-mono text-xs tabular-nums" :class="clipping ? 'text-destructive' : 'text-muted-foreground'">
      {{ clipping ? "破音" : db }}
    </span>
  </div>
</template>
