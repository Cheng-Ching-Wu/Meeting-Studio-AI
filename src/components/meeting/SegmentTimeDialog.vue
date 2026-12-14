<script setup lang="ts">
// Change a segment's start and end (F-08), typed or taken from the playhead.
import { computed, ref, watch } from "vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { formatClockPrecise, parseClock } from "@/lib/format";
import { timeProblem } from "@/lib/segments";
import type { Segment } from "@/types/backend";

const props = defineProps<{
  segment: Segment | null;
  /** The playhead, for 「用播放位置」. */
  nowMs: number;
  durationMs: number | null;
}>();
const emit = defineEmits<{ save: [startMs: number, endMs: number]; close: [] }>();

const start = ref("");
const end = ref("");
watch(
  () => props.segment,
  (s) => {
    if (!s) return;
    start.value = formatClockPrecise(s.startMs);
    end.value = formatClockPrecise(s.endMs);
  },
);

const problem = computed(() => timeProblem(parseClock(start.value), parseClock(end.value), props.durationMs));

function submit() {
  const a = parseClock(start.value);
  const b = parseClock(end.value);
  if (problem.value || a === null || b === null) return;
  emit("save", a, b);
}
</script>

<template>
  <Dialog :open="!!segment" @update:open="(o) => !o && emit('close')">
    <DialogContent class="sm:max-w-sm">
      <DialogHeader>
        <DialogTitle>修改段落時間</DialogTitle>
        <DialogDescription>格式為「分:秒」，例如 01:23.4。可以先在播放器找到位置，再按「用播放位置」。</DialogDescription>
      </DialogHeader>
      <form class="flex flex-col gap-3" @submit.prevent="submit">
        <div class="flex items-end gap-2">
          <div class="flex flex-1 flex-col gap-1.5">
            <Label for="segment-start">開始</Label>
            <Input id="segment-start" v-model="start" class="font-mono tabular-nums" />
          </div>
          <Button type="button" variant="outline" size="sm" @click="start = formatClockPrecise(nowMs)">用播放位置</Button>
        </div>
        <div class="flex items-end gap-2">
          <div class="flex flex-1 flex-col gap-1.5">
            <Label for="segment-end">結束</Label>
            <Input id="segment-end" v-model="end" class="font-mono tabular-nums" />
          </div>
          <Button type="button" variant="outline" size="sm" @click="end = formatClockPrecise(nowMs)">用播放位置</Button>
        </div>
        <p v-if="problem" role="alert" class="text-xs text-destructive">{{ problem }}</p>
        <DialogFooter>
          <Button type="button" variant="ghost" @click="emit('close')">取消</Button>
          <Button type="submit" :disabled="!!problem">儲存</Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>
</template>
