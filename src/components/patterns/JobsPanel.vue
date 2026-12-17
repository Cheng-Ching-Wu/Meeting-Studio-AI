<script setup lang="ts">
import { computed, ref } from "vue";
import { useIntervalFn } from "@vueuse/core";
import { AlertCircle, CheckCircle2, ListX, Loader2, RotateCcw, X, XCircle } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { elapsedMs, formatElapsed, formatRemaining, isActive, jobLabel, stageLabel, STATUS_LABEL } from "@/lib/jobs";
import { useJobsStore } from "@/stores/jobs";
import type { JobView } from "@/types/backend";

const store = useJobsStore();
// Elapsed times tick once a second (only while the panel is open).
const now = ref(Date.now());
useIntervalFn(() => (now.value = Date.now()), 1000);

const unfinished = computed(() => store.jobs.filter((j) => !["succeeded", "failed", "cancelled"].includes(j.status)));
const finished = computed(() => store.jobs.filter((j) => ["succeeded", "failed", "cancelled"].includes(j.status)));

function elapsed(j: JobView) {
  return formatElapsed(elapsedMs(j, now.value));
}

/** Remaining time of a running transcription, or null for other jobs. */
function eta(j: JobView) {
  if (j.kind !== "transcribe" || j.status !== "running" || j.progress === null) return null;
  const left = formatRemaining(store.remaining(j, now.value));
  return left ? `預計還要${left}` : "正在估算剩餘時間";
}
</script>

<template>
  <div class="flex max-h-[28rem] w-[26rem] flex-col">
    <div class="flex items-start gap-2 border-b border-border px-4 py-3">
      <div class="min-w-0 flex-1">
        <h2 class="text-sm font-medium">背景作業</h2>
        <p class="text-xs text-muted-foreground">需要 GPU 的作業一次執行一個，下載可同時進行。</p>
      </div>
      <Button
        v-if="finished.length"
        size="sm"
        variant="ghost"
        class="h-7 shrink-0"
        :title="`從清單移除 ${finished.length} 個已完成、失敗或已取消的作業`"
        @click="store.dismissFinished()"
      >
        <ListX class="size-3.5" />清除已結束
      </Button>
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto">
      <p v-if="!store.jobs.length" class="px-4 py-8 text-center text-sm text-muted-foreground">目前沒有背景作業。</p>

      <ul class="divide-y divide-border">
        <li v-for="j in [...unfinished, ...finished]" :key="j.id" class="flex flex-col gap-1.5 px-4 py-3 text-sm">
          <div class="flex items-center gap-2">
            <Loader2 v-if="j.status === 'running'" class="size-4 shrink-0 animate-spin text-primary" aria-hidden="true" />
            <CheckCircle2 v-else-if="j.status === 'succeeded'" class="size-4 shrink-0 text-success" aria-hidden="true" />
            <XCircle v-else-if="j.status === 'failed'" class="size-4 shrink-0 text-destructive" aria-hidden="true" />
            <AlertCircle v-else-if="j.status === 'interrupted'" class="size-4 shrink-0 text-warning" aria-hidden="true" />
            <span v-else class="size-4 shrink-0" aria-hidden="true" />
            <span class="min-w-0 flex-1 truncate font-medium">{{ jobLabel(j) }}{{ store.titleSuffix(j) }}</span>
            <span class="shrink-0 text-xs text-muted-foreground">{{ STATUS_LABEL[j.status] }}</span>
          </div>

          <template v-if="isActive(j)">
            <Progress
              v-if="j.status === 'running' && j.progress !== null"
              :model-value="j.progress * 100"
              class="h-1.5"
              :aria-label="`${jobLabel(j)}進度`"
            />
            <!-- Unmeasurable work: say so instead of drawing a fake percentage. -->
            <div v-else-if="j.status === 'running'" class="h-1.5 overflow-hidden rounded-full bg-primary/15" role="progressbar" aria-label="進度無法估計">
              <div class="h-full w-1/3 animate-pulse rounded-full bg-primary/60" />
            </div>
          </template>

          <p class="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
            <span v-if="j.status === 'running' && stageLabel(j.stage)">{{ stageLabel(j.stage) }}</span>
            <span v-if="j.status === 'running' && j.progress !== null">{{ Math.floor(j.progress * 100) }}%</span>
            <span v-if="elapsed(j)">耗時 {{ elapsed(j) }}</span>
            <span v-if="eta(j)">{{ eta(j) }}</span>
            <span v-if="j.attempts > 1">第 {{ j.attempts }} 次執行</span>
          </p>
          <p v-if="j.errorMessage && j.status !== 'cancelled'" class="text-xs" :class="j.status === 'interrupted' ? 'text-warning' : 'text-destructive'">
            {{ j.errorMessage }}
          </p>

          <div class="flex justify-end gap-1.5">
            <Button v-if="isActive(j) || j.status === 'interrupted'" size="sm" variant="ghost" class="h-7" @click="store.cancel(j)">
              取消
            </Button>
            <Button v-if="['failed', 'cancelled', 'interrupted'].includes(j.status)" size="sm" variant="outline" class="h-7" @click="store.retry(j)">
              <RotateCcw class="size-3.5" />{{ j.status === "interrupted" ? "繼續" : "重試" }}
            </Button>
            <Button
              v-if="['succeeded', 'failed', 'cancelled'].includes(j.status)"
              size="icon"
              variant="ghost"
              class="size-7"
              :aria-label="`從清單移除：${jobLabel(j)}${store.titleSuffix(j)}`"
              @click="store.dismiss(j)"
            >
              <X class="size-3.5" />
            </Button>
          </div>
        </li>
      </ul>
    </div>
  </div>
</template>
