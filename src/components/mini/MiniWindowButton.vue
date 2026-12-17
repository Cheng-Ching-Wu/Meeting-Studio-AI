<script setup lang="ts">
// "縮小為精簡視窗": shown only while a recording or a background job runs.
import { computed } from "vue";
import { Minimize2 } from "@lucide/vue";
import { toast } from "vue-sonner";
import { Button } from "@/components/ui/button";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { useJobsStore } from "@/stores/jobs";
import { useRecordingStore } from "@/stores/recording";

withDefaults(defineProps<{ compact?: boolean }>(), { compact: false });

const rec = useRecordingStore();
const jobs = useJobsStore();
const visible = computed(() => inTauri() && (rec.active || jobs.active.length > 0));

async function shrink() {
  try {
    await ipc.miniWindowShow();
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "無法開啟精簡視窗");
  }
}
</script>

<template>
  <button
    v-if="visible && compact"
    type="button"
    class="flex items-center gap-1.5 rounded-sm hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
    @click="shrink"
  >
    <Minimize2 class="size-3.5" aria-hidden="true" />縮小為精簡視窗
  </button>
  <Button v-else-if="visible" variant="outline" size="sm" @click="shrink"><Minimize2 />縮小為精簡視窗</Button>
</template>
