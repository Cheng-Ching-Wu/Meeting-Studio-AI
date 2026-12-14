<script setup lang="ts">
// Add tags to several meetings at once (F-10); existing tags stay.
import { computed, ref, watch } from "vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ipc, IpcError } from "@/lib/ipc";
import { parseTags } from "@/lib/meetings";

const props = defineProps<{ ids: string[] }>();
const emit = defineEmits<{ saved: []; close: [] }>();

const raw = ref("");
const saving = ref(false);
const error = ref<string | null>(null);
const tags = computed(() => parseTags(raw.value));
watch(() => props.ids, () => {
  raw.value = "";
  error.value = null;
});

async function submit() {
  if (!tags.value.length || saving.value) return;
  saving.value = true;
  error.value = null;
  try {
    await ipc.meetingsAddTags(props.ids, tags.value);
    emit("saved");
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法加入標籤";
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <Dialog :open="ids.length > 0" @update:open="(o) => !o && emit('close')">
    <DialogContent class="sm:max-w-sm">
      <DialogHeader>
        <DialogTitle>為 {{ ids.length }} 場會議加入標籤</DialogTitle>
        <DialogDescription>原有的標籤會保留。</DialogDescription>
      </DialogHeader>
      <form class="flex flex-col gap-3" @submit.prevent="submit">
        <div class="flex flex-col gap-1.5">
          <Label for="batch-tags">標籤</Label>
          <Input id="batch-tags" v-model="raw" placeholder="用逗號或頓號分隔" />
        </div>
        <p v-if="error" role="alert" class="text-xs text-destructive">{{ error }}</p>
        <DialogFooter>
          <Button type="button" variant="ghost" @click="emit('close')">取消</Button>
          <Button type="submit" :disabled="!tags.length || saving">加入</Button>
        </DialogFooter>
      </form>
    </DialogContent>
  </Dialog>
</template>
