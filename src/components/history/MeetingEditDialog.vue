<script setup lang="ts">
// Edit a meeting's name, date, tags and notes (F-10).
import { computed, ref, watch } from "vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { ipc, IpcError } from "@/lib/ipc";
import { parseTags } from "@/lib/meetings";
import type { MeetingSummary } from "@/types/backend";

const props = defineProps<{ meeting: MeetingSummary | null }>();
const emit = defineEmits<{ saved: []; close: [] }>();

const title = ref("");
const date = ref("");
const tags = ref("");
const notes = ref("");
const saving = ref(false);
const error = ref<string | null>(null);

watch(
  () => props.meeting,
  (m) => {
    if (!m) return;
    title.value = m.title;
    date.value = m.meetingDate;
    tags.value = m.tags.join("、");
    notes.value = m.notes ?? "";
    error.value = null;
  },
);

const problem = computed(() => {
  if (!title.value.trim()) return "會議名稱不能空白";
  if (!date.value) return "請選擇會議日期";
  if (parseTags(tags.value).length > 20) return "標籤最多 20 個";
  return null;
});

async function submit() {
  const m = props.meeting;
  if (!m || problem.value || saving.value) return;
  saving.value = true;
  error.value = null;
  try {
    await ipc.meetingUpdate(m.id, {
      title: title.value.trim(),
      meetingDate: date.value,
      tags: parseTags(tags.value),
      notes: notes.value.trim() ? notes.value : null,
    });
    emit("saved");
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法儲存會議資訊";
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <Dialog :open="!!meeting" @update:open="(o) => !o && emit('close')">
    <DialogContent class="sm:max-w-md">
      <DialogHeader>
        <DialogTitle>編輯會議資訊</DialogTitle>
        <DialogDescription>名稱也會出現在搜尋與匯出的檔名中。</DialogDescription>
      </DialogHeader>
      <form class="flex flex-col gap-3" @submit.prevent="submit">
        <div class="flex flex-col gap-1.5">
          <Label for="edit-title">名稱</Label>
          <Input id="edit-title" v-model="title" maxlength="200" />
        </div>
        <div class="flex flex-col gap-1.5">
          <Label for="edit-date">日期</Label>
          <Input id="edit-date" v-model="date" type="date" />
        </div>
        <div class="flex flex-col gap-1.5">
          <Label for="edit-tags">標籤</Label>
          <Input id="edit-tags" v-model="tags" placeholder="用逗號或頓號分隔，例如：週會、產品" />
        </div>
        <div class="flex flex-col gap-1.5">
          <Label for="edit-notes">備註</Label>
          <Textarea id="edit-notes" v-model="notes" rows="4" maxlength="20000" />
        </div>
        <p v-if="problem || error" role="alert" class="text-xs text-destructive">{{ problem ?? error }}</p>
        <DialogFooter>
          <Button type="button" variant="ghost" @click="emit('close')">取消</Button>
          <Button type="submit" :disabled="!!problem || saving">儲存</Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>
</template>
