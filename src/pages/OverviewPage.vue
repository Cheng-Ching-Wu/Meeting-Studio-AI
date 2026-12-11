<script setup lang="ts">
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { CalendarClock, FilePlus2, History, Mic } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import EmptyState from "@/components/patterns/EmptyState.vue";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { formatDurationLong } from "@/lib/format";
import type { OverviewStats } from "@/types/backend";

const router = useRouter();
const stats = ref<OverviewStats | null>(null);
const error = ref<string | null>(null);

async function load() {
  error.value = null;
  if (!inTauri()) {
    error.value = "需在桌面應用程式中執行才能讀取資料";
    return;
  }
  try {
    stats.value = await ipc.overviewStats();
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "讀取統計資料失敗";
  }
}

onMounted(load);
</script>

<template>
  <div>
    <PageHeader title="總覽">
      <template #actions>
        <Button variant="outline" size="sm" @click="router.push('/recording')">
          <Mic class="size-4" />開始錄音
        </Button>
        <Button size="sm" @click="router.push('/new')"><FilePlus2 class="size-4" />新增會議</Button>
      </template>
    </PageHeader>

    <div class="flex flex-col gap-6 px-8 py-6">
      <p v-if="error" class="text-sm text-destructive" role="alert">
        {{ error }} <Button variant="link" size="sm" class="px-1" @click="load">重試</Button>
      </p>

      <section aria-label="統計" class="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <Card v-for="item in [
          { label: '會議數', value: stats ? String(stats.meetingCount) : null },
          { label: '累計錄音長度', value: stats ? formatDurationLong(stats.totalDurationMs) : null },
          { label: '已產生摘要', value: stats ? String(stats.summarizedCount) : null },
          { label: '處理中作業', value: stats ? String(stats.activeJobs) : null },
        ]" :key="item.label" class="gap-1 py-4">
          <CardContent class="px-4">
            <p class="text-xs text-muted-foreground">{{ item.label }}</p>
            <p v-if="item.value !== null" class="mt-1 text-2xl font-semibold tabular-nums">{{ item.value }}</p>
            <Skeleton v-else-if="!error" class="mt-2 h-7 w-16" />
            <p v-else class="mt-1 text-2xl font-semibold text-muted-foreground">—</p>
          </CardContent>
        </Card>
      </section>

      <section aria-labelledby="recent-heading">
        <h2 id="recent-heading" class="mb-2 text-sm font-medium">近期會議</h2>
        <Card class="py-0">
          <EmptyState
            v-if="stats && stats.meetingCount === 0"
            :icon="CalendarClock"
            title="還沒有任何會議"
            description="匯入一段會議錄音，或直接開始錄音。處理完成後，逐字稿與摘要會出現在這裡。"
          >
            <Button size="sm" @click="router.push('/new')"><FilePlus2 class="size-4" />新增會議</Button>
          </EmptyState>
          <EmptyState
            v-else-if="stats"
            :icon="History"
            title="會議列表將於歷史會議功能完成後顯示"
          />
          <div v-else class="flex flex-col gap-2 p-4">
            <Skeleton v-for="i in 3" :key="i" class="h-10 w-full" />
          </div>
        </Card>
      </section>
    </div>
  </div>
</template>
