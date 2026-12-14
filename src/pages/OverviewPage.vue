<script setup lang="ts">
// Overview (F-13): this month at a glance, what needs attention, recent
// meetings and how much space the data takes.
import { computed, onMounted, ref } from "vue";
import { RouterLink, useRouter } from "vue-router";
import { watchDebounced } from "@vueuse/core";
import { AlertTriangle, CalendarClock, ChevronRight, FilePlus2, Mic } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import EmptyState from "@/components/patterns/EmptyState.vue";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { formatBytes, formatDurationLong } from "@/lib/format";
import { dateGroupLabel, meetingRoute, SUMMARY_STATUS_LABEL } from "@/lib/library";
import { MEETING_STATUS_LABEL } from "@/lib/meetings";
import { useJobsStore } from "@/stores/jobs";
import type { LibraryItem, OverviewStats } from "@/types/backend";

const router = useRouter();
const jobs = useJobsStore();
const stats = ref<OverviewStats | null>(null);
const recent = ref<LibraryItem[] | null>(null);
const error = ref<string | null>(null);

async function load() {
  error.value = null;
  if (!inTauri()) {
    error.value = "需在桌面應用程式中執行才能讀取資料";
    return;
  }
  try {
    const [s, page] = await Promise.all([ipc.overviewStats(), ipc.meetingsSearch({ limit: 5, sort: "dateDesc" })]);
    stats.value = s;
    recent.value = page.items;
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "讀取統計資料失敗";
  }
}

onMounted(load);
watchDebounced(() => jobs.jobs.map((j) => j.status).join(), load, { debounce: 800 });

const monthLabel = `${new Date().getMonth() + 1} 月`;
const cards = computed(() => {
  const s = stats.value;
  return [
    { label: `${monthLabel}會議`, value: s ? `${s.monthMeetingCount} 場` : null, sub: s ? `全部 ${s.meetingCount} 場` : "" },
    { label: `${monthLabel}錄音時數`, value: s ? formatDurationLong(s.monthDurationMs) : null, sub: s ? `累計 ${formatDurationLong(s.totalDurationMs)}` : "" },
    { label: "已產生摘要", value: s ? `${s.summarizedCount} 場` : null, sub: s && s.staleSummaries ? `${s.staleSummaries} 場待更新` : "" },
    { label: "處理中作業", value: s ? String(s.activeJobs) : null, sub: s && s.failedJobs ? `${s.failedJobs} 個失敗` : "" },
  ];
});

const attention = computed(() => {
  const s = stats.value;
  if (!s) return [];
  const out: string[] = [];
  if (s.failedJobs) out.push(`${s.failedJobs} 個作業失敗或中斷，可在作業面板重試或移除`);
  if (s.staleSummaries) out.push(`${s.staleSummaries} 場會議的逐字稿改過，摘要可能需要更新`);
  return out;
});

const storage = computed(() => {
  const st = stats.value?.storage;
  if (!st) return [];
  return [
    { label: "會議與音訊", bytes: st.meetingsBytes },
    { label: "模型", bytes: st.modelsBytes },
    { label: "資料庫", bytes: st.databaseBytes },
  ];
});
const usedBytes = computed(() => storage.value.reduce((n, x) => n + x.bytes, 0));
const lowSpace = computed(() => {
  const free = stats.value?.storage.freeBytes;
  return free !== null && free !== undefined && free < 10e9;
});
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
        <Card v-for="item in cards" :key="item.label" class="gap-1 py-4">
          <CardContent class="px-4">
            <p class="text-xs text-muted-foreground">{{ item.label }}</p>
            <p v-if="item.value !== null" class="mt-1 text-2xl font-semibold tabular-nums">{{ item.value }}</p>
            <Skeleton v-else-if="!error" class="mt-2 h-7 w-16" />
            <p v-else class="mt-1 text-2xl font-semibold text-muted-foreground">—</p>
            <p class="mt-0.5 h-4 text-xs text-muted-foreground">{{ item.sub }}</p>
          </CardContent>
        </Card>
      </section>

      <section v-if="attention.length" aria-label="需要留意" class="flex flex-col gap-1.5">
        <p v-for="a in attention" :key="a" class="flex items-start gap-2 text-sm text-warning">
          <AlertTriangle class="mt-0.5 size-4 shrink-0" aria-hidden="true" />{{ a }}
        </p>
      </section>

      <section aria-labelledby="recent-heading">
        <div class="mb-2 flex items-center justify-between">
          <h2 id="recent-heading" class="text-sm font-medium">近期會議</h2>
          <Button v-if="recent?.length" variant="link" size="sm" class="h-auto p-0 text-xs" as-child>
            <RouterLink :to="{ name: 'history' }">全部會議<ChevronRight class="size-3.5" aria-hidden="true" /></RouterLink>
          </Button>
        </div>
        <Card class="py-0">
          <EmptyState
            v-if="recent && recent.length === 0"
            :icon="CalendarClock"
            title="還沒有任何會議"
            description="匯入一段會議錄音，或直接開始錄音。處理完成後，逐字稿與摘要會出現在這裡。"
          >
            <Button size="sm" @click="router.push('/new')"><FilePlus2 class="size-4" />新增會議</Button>
          </EmptyState>
          <ul v-else-if="recent" class="divide-y divide-border">
            <li v-for="m in recent" :key="m.id">
              <RouterLink
                :to="meetingRoute(m)"
                class="flex items-center gap-4 px-4 py-3 hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
              >
                <div class="min-w-0 flex-1">
                  <p class="truncate text-sm font-medium">{{ m.title }}</p>
                  <p class="mt-0.5 flex flex-wrap gap-x-3 text-xs text-muted-foreground">
                    <span>{{ dateGroupLabel(m.meetingDate) }}</span>
                    <span v-if="m.durationMs">{{ formatDurationLong(m.durationMs) }}</span>
                    <span>{{ MEETING_STATUS_LABEL[m.transcriptStatus] }}</span>
                    <span>{{ SUMMARY_STATUS_LABEL[m.summaryStatus] }}</span>
                  </p>
                </div>
                <ChevronRight class="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
              </RouterLink>
            </li>
          </ul>
          <div v-else class="flex flex-col gap-2 p-4">
            <Skeleton v-for="i in 3" :key="i" class="h-10 w-full" />
          </div>
        </Card>
      </section>

      <section aria-labelledby="storage-heading">
        <div class="mb-2 flex items-center justify-between">
          <h2 id="storage-heading" class="text-sm font-medium">儲存空間</h2>
          <Button variant="link" size="sm" class="h-auto p-0 text-xs" as-child>
            <RouterLink :to="{ name: 'settings' }">備份與資料設定<ChevronRight class="size-3.5" aria-hidden="true" /></RouterLink>
          </Button>
        </div>
        <Card class="py-4">
          <CardContent class="px-4">
            <div v-if="stats" class="flex flex-col gap-3">
              <p class="text-sm">
                共使用 <span class="font-semibold tabular-nums">{{ formatBytes(usedBytes) }}</span>
                <span v-if="stats.storage.freeBytes !== null" class="text-muted-foreground" :class="lowSpace ? 'text-warning' : ''">
                  · 磁碟剩餘 {{ formatBytes(stats.storage.freeBytes) }}<template v-if="lowSpace">，空間偏少</template>
                </span>
              </p>
              <div class="flex h-2 overflow-hidden rounded-full bg-muted" aria-hidden="true">
                <div
                  v-for="(s, i) in storage"
                  :key="s.label"
                  class="h-full"
                  :class="['bg-primary', 'bg-primary/60', 'bg-primary/30'][i]"
                  :style="{ width: usedBytes ? `${(s.bytes / usedBytes) * 100}%` : '0%' }"
                />
              </div>
              <dl class="grid grid-cols-3 gap-2 text-xs">
                <div v-for="(s, i) in storage" :key="s.label" class="flex items-center gap-1.5">
                  <span class="size-2 rounded-full" :class="['bg-primary', 'bg-primary/60', 'bg-primary/30'][i]" aria-hidden="true" />
                  <dt class="text-muted-foreground">{{ s.label }}</dt>
                  <dd class="tabular-nums">{{ formatBytes(s.bytes) }}</dd>
                </div>
              </dl>
              <p v-if="stats.archivedCount" class="text-xs text-muted-foreground">另有 {{ stats.archivedCount }} 場封存的會議，不計入上方統計。</p>
            </div>
            <Skeleton v-else-if="!error" class="h-16 w-full" />
          </CardContent>
        </Card>
      </section>
    </div>
  </div>
</template>
