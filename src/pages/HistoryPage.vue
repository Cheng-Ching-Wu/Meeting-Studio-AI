<script setup lang="ts">
// Meeting list. Search, filters and archiving arrive in Phase 4; for now
// this is the way back into a meeting's transcript.
import { onMounted, ref, watch } from "vue";
import { RouterLink } from "vue-router";
import { AudioLines, Plus } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import EmptyState from "@/components/patterns/EmptyState.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { formatDurationLong } from "@/lib/format";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { MEETING_STATUS_LABEL } from "@/lib/meetings";
import { useJobsStore } from "@/stores/jobs";
import type { MeetingSummary } from "@/types/backend";

const meetings = ref<MeetingSummary[] | null>(null);
const error = ref<string | null>(null);
const jobs = useJobsStore();

async function load() {
  if (!inTauri()) {
    meetings.value = [];
    return;
  }
  try {
    meetings.value = await ipc.meetingsList(200);
    error.value = null;
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法讀取會議清單";
  }
}

onMounted(load);
// Statuses change as transcriptions finish.
watch(() => jobs.jobs.filter((j) => j.meetingId).map((j) => j.status).join(), load);

const TONE: Record<string, string> = {
  done: "text-success",
  failed: "text-destructive",
  processing: "text-primary",
  queued: "text-muted-foreground",
  none: "text-muted-foreground",
};
</script>

<template>
  <div>
    <PageHeader title="歷史會議" description="所有匯入的會議，最新的在最上面。搜尋與篩選會在 Phase 4 加入。">
      <template #actions>
        <Button size="sm" as-child>
          <RouterLink :to="{ name: 'new-meeting' }"><Plus class="size-4" aria-hidden="true" />新增會議</RouterLink>
        </Button>
      </template>
    </PageHeader>
    <div class="px-8 py-6">
      <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
      <div v-else-if="meetings === null" class="flex flex-col gap-2">
        <Skeleton v-for="i in 4" :key="i" class="h-14 w-full" />
      </div>
      <EmptyState v-else-if="!meetings.length" :icon="AudioLines" title="還沒有會議" description="匯入一段會議錄音，就會在這裡出現。">
        <Button size="sm" as-child><RouterLink :to="{ name: 'new-meeting' }">新增會議</RouterLink></Button>
      </EmptyState>
      <ul v-else class="divide-y divide-border">
        <li v-for="m in meetings" :key="m.id">
          <RouterLink
            :to="{ name: 'meeting', params: { id: m.id } }"
            class="flex items-center gap-4 rounded-md px-2 py-3 hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
          >
            <div class="min-w-0 flex-1">
              <p class="truncate text-sm font-medium">{{ m.title }}</p>
              <p class="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
                <span>{{ m.meetingDate }}</span>
                <span v-if="m.durationMs">{{ formatDurationLong(m.durationMs) }}</span>
                <Badge v-for="t in m.tags" :key="t" variant="secondary" class="font-normal">{{ t }}</Badge>
              </p>
            </div>
            <span class="shrink-0 text-xs" :class="TONE[m.transcriptStatus]">{{ MEETING_STATUS_LABEL[m.transcriptStatus] }}</span>
          </RouterLink>
        </li>
      </ul>
    </div>
  </div>
</template>
