<script setup lang="ts">
// Re-apply the dictionary to a finished transcript (F-07/F-08): preview
// every change, keep or drop each, write the kept ones as a new version.
import { computed, ref, watch } from "vue";
import { RouterLink } from "vue-router";
import { toast } from "vue-sonner";
import { Loader2 } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { formatClock } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { diffText } from "@/lib/versions";
import type { DictionaryPreview } from "@/types/backend";

const props = defineProps<{ meetingId: string }>();
const open = defineModel<boolean>("open", { required: true });
const emit = defineEmits<{ applied: [] }>();

const preview = ref<DictionaryPreview | null>(null);
const error = ref<string | null>(null);
const kept = ref(new Set<number>());
const applying = ref(false);

watch(open, async (o) => {
  if (!o) return;
  preview.value = null;
  error.value = null;
  try {
    const p = await ipc.dictionaryPreview(props.meetingId);
    preview.value = p;
    kept.value = new Set(p.changes.map((c) => c.seq));
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法預覽";
  }
});

const visible = computed(() => preview.value?.changes.filter((c) => !c.edited) ?? []);
const editedCount = computed(() => preview.value?.changes.filter((c) => c.edited).length ?? 0);

function toggle(seq: number, on: boolean) {
  const s = new Set(kept.value);
  if (on) s.add(seq);
  else s.delete(seq);
  kept.value = s;
}

async function apply() {
  const p = preview.value;
  if (!p || applying.value) return;
  const changes = p.changes.filter((c) => kept.value.has(c.seq)).map((c) => ({ seq: c.seq, normalizedText: c.after }));
  if (!changes.length) return;
  applying.value = true;
  try {
    await ipc.dictionaryApply({ meetingId: props.meetingId, versionId: p.versionId, changes });
    toast.success(`已套用字典，更新 ${changes.length} 段`, { description: "套用前的內容保存成一個版本，可在「版本記錄」查看。" });
    open.value = false;
    emit("applied");
  } catch (e) {
    toast.error("套用失敗", { description: e instanceof IpcError ? e.message : undefined });
  } finally {
    applying.value = false;
  }
}
</script>

<template>
  <Dialog v-model:open="open">
    <DialogContent class="flex max-h-[80vh] flex-col gap-4 sm:max-w-3xl">
      <DialogHeader>
        <DialogTitle>套用字典</DialogTitle>
        <DialogDescription>
          用目前啟用的
          <RouterLink :to="{ name: 'vocabulary' }" class="underline underline-offset-2">專有名詞</RouterLink>
          重新整理這份逐字稿的文字（簡轉繁、替換規則、保留詞）。先看會改哪些地方，確認後才會寫入新版本。
        </DialogDescription>
      </DialogHeader>

      <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
      <div v-else-if="!preview" class="flex flex-col gap-2" role="status" aria-label="比對中">
        <Skeleton v-for="i in 4" :key="i" class="h-10 w-full" />
      </div>
      <p v-else-if="!preview.changes.length" class="py-6 text-center text-sm text-muted-foreground">
        套用目前的字典不會改變任何段落。
      </p>
      <template v-else>
        <p class="text-xs text-muted-foreground">
          {{ preview.segments }} 段中有 {{ preview.changes.length }} 段會改變。取消勾選的段落維持原樣。
          <template v-if="editedCount">另有 {{ editedCount }} 段你手動修改過，畫面仍以你的修改為準。</template>
        </p>
        <ul v-if="visible.length" class="min-h-0 flex-1 divide-y divide-border overflow-y-auto pr-2">
          <li v-for="c in visible" :key="c.seq" class="flex items-start gap-3 py-2 text-sm">
            <input
              type="checkbox"
              class="mt-1 accent-primary"
              :checked="kept.has(c.seq)"
              :aria-label="`套用 ${formatClock(c.startMs)} 的修改`"
              @change="toggle(c.seq, ($event.target as HTMLInputElement).checked)"
            />
            <span class="w-14 shrink-0 pt-0.5 font-mono text-xs tabular-nums text-muted-foreground">{{ formatClock(c.startMs) }}</span>
            <p class="selectable min-w-0 flex-1 whitespace-pre-wrap leading-relaxed" :class="kept.has(c.seq) ? '' : 'opacity-50'">
              <span
                v-for="(p, k) in diffText(c.before ?? '', c.after)"
                :key="k"
                :class="p.op === 'del' ? 'bg-destructive/15 text-destructive line-through' : p.op === 'ins' ? 'bg-success/15 text-success' : ''"
              >{{ p.text }}</span>
            </p>
          </li>
        </ul>
      </template>

      <DialogFooter>
        <Button variant="ghost" @click="open = false">取消</Button>
        <Button :disabled="!preview || !kept.size || applying" @click="apply">
          <Loader2 v-if="applying" class="size-4 animate-spin" aria-hidden="true" />
          套用{{ kept.size ? `（${kept.size} 段）` : "" }}
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
