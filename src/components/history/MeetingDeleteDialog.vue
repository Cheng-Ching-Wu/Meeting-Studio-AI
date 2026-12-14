<script setup lang="ts">
// Confirm deleting meetings, after listing the files that go with them (F-10).
import { computed, ref, watch } from "vue";
import { Loader2 } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { formatBytes } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import type { DeletePlan, DeleteReport } from "@/types/backend";

const props = defineProps<{ ids: string[] }>();
const emit = defineEmits<{ deleted: [report: DeleteReport]; close: [] }>();

const plan = ref<DeletePlan | null>(null);
const error = ref<string | null>(null);
const deleting = ref(false);
const open = computed(() => props.ids.length > 0);

watch(
  () => props.ids,
  async (ids) => {
    plan.value = null;
    error.value = null;
    if (!ids.length) return;
    try {
      plan.value = await ipc.meetingsDeletePreview(ids);
    } catch (e) {
      error.value = e instanceof IpcError ? e.message : "無法列出要刪除的檔案";
    }
  },
);

const SHOWN_TITLES = 5;
const titleLine = computed(() => {
  const t = plan.value?.titles ?? [];
  const head = t.slice(0, SHOWN_TITLES).map((x) => `「${x}」`).join("、");
  return t.length > SHOWN_TITLES ? `${head} 等 ${t.length} 場` : head;
});

async function confirm() {
  if (!plan.value || plan.value.busy.length || deleting.value) return;
  deleting.value = true;
  error.value = null;
  try {
    emit("deleted", await ipc.meetingsDelete(props.ids));
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "刪除失敗";
  } finally {
    deleting.value = false;
  }
}
</script>

<template>
  <Dialog :open="open" @update:open="(o) => !o && emit('close')">
    <DialogContent class="sm:max-w-lg">
      <DialogHeader>
        <DialogTitle>刪除 {{ ids.length }} 場會議？</DialogTitle>
        <DialogDescription>逐字稿、摘要、版本紀錄與下列檔案都會永久刪除，無法復原。</DialogDescription>
      </DialogHeader>

      <div v-if="!plan && !error" class="flex items-center gap-2 py-4 text-sm text-muted-foreground">
        <Loader2 class="size-4 animate-spin" aria-hidden="true" />正在列出檔案…
      </div>
      <div v-else-if="plan" class="flex flex-col gap-3 text-sm">
        <p class="break-words">{{ titleLine }}</p>
        <p v-if="plan.busy.length" role="alert" class="text-destructive">
          「{{ plan.busy.join("」、「") }}」還有作業在排隊或執行中，請先在作業面板取消或等它完成。
        </p>
        <div>
          <p class="mb-1 font-medium">將刪除 {{ plan.files.length }} 個檔案，共 {{ formatBytes(plan.totalBytes) }}</p>
          <ul v-if="plan.files.length" class="max-h-48 overflow-y-auto rounded-md border border-border p-2 font-mono text-xs">
            <li v-for="f in plan.files" :key="f.path" class="flex justify-between gap-3">
              <span class="truncate" :title="f.path">{{ f.path }}</span>
              <span class="shrink-0 text-muted-foreground">{{ formatBytes(f.sizeBytes) }}</span>
            </li>
          </ul>
        </div>
        <p v-if="plan.sharedKept" class="text-xs text-muted-foreground">
          另有 {{ plan.sharedKept }} 個音訊檔仍被複製出的會議使用，會保留下來。
        </p>
      </div>
      <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>

      <DialogFooter>
        <Button variant="ghost" @click="emit('close')">取消</Button>
        <Button variant="destructive" :disabled="!plan || !!plan.busy.length || deleting" @click="confirm">
          <Loader2 v-if="deleting" class="size-4 animate-spin" aria-hidden="true" />永久刪除
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
