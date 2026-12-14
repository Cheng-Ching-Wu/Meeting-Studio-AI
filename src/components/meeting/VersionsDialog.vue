<script setup lang="ts">
// Version history (F-08): every kept version, compared with the current one.
import { computed, ref, shallowRef, watch } from "vue";
import { toast } from "vue-sonner";
import { Loader2, RotateCcw } from "@lucide/vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { formatClock } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { displayText, speakerColor, speakerName } from "@/lib/transcript";
import { compareVersions, diffText, VERSION_SOURCE_LABEL, type DiffRow } from "@/lib/versions";
import type { Segment, Speaker, Transcript, VersionSummary } from "@/types/backend";

const props = defineProps<{ meetingId: string; current: Transcript }>();
const open = defineModel<boolean>("open", { required: true });
const emit = defineEmits<{ restored: [] }>();

const versions = ref<VersionSummary[] | null>(null);
const selected = ref<string | null>(null);
const other = shallowRef<Transcript | null>(null);
const loadingOther = ref(false);
const error = ref<string | null>(null);
const onlyChanges = ref(true);

watch(open, async (o) => {
  if (!o) return;
  versions.value = null;
  other.value = null;
  error.value = null;
  try {
    versions.value = await ipc.versionsList(props.meetingId);
    selected.value = versions.value.find((v) => !v.isCurrent)?.id ?? null;
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法讀取版本記錄";
  }
});

watch(selected, async (id) => {
  other.value = null;
  if (!id) return;
  loadingOther.value = true;
  try {
    other.value = await ipc.transcriptGetVersion(props.meetingId, id);
  } catch (e) {
    error.value = e instanceof IpcError ? e.message : "無法讀取這個版本";
  } finally {
    loadingOther.value = false;
  }
});

const selectedVersion = computed(() => versions.value?.find((v) => v.id === selected.value) ?? null);
const currentVersion = computed(() => versions.value?.find((v) => v.isCurrent) ?? null);
const mapOf = (t: Transcript | null) => new Map<string, Speaker>((t?.speakers ?? []).map((s) => [s.id, s]));
const speakersA = computed(() => mapOf(other.value));
const speakersB = computed(() => mapOf(props.current));

const rows = computed<DiffRow[]>(() =>
  other.value ? compareVersions(other.value.segments, props.current.segments, speakersA.value, speakersB.value) : [],
);
const shown = computed(() => (onlyChanges.value ? rows.value.filter((r) => r.kind !== "same") : rows.value));
const counts = computed(() => ({
  changed: rows.value.filter((r) => r.kind === "changed").length,
  added: rows.value.filter((r) => r.kind === "added").length,
  removed: rows.value.filter((r) => r.kind === "removed").length,
}));

function who(s: Segment | null, m: Map<string, Speaker>) {
  return s?.speakerId ? m.get(s.speakerId) : undefined;
}

const confirming = ref(false);
const restoring = ref(false);
watch(selected, () => (confirming.value = false));

async function restore() {
  const v = selectedVersion.value;
  if (!v || restoring.value) return;
  restoring.value = true;
  try {
    await ipc.versionRestore(props.meetingId, v.id);
    toast.success(`已還原成第 ${v.versionNo} 版的內容`, { description: "還原前的內容也保存成一個版本。" });
    open.value = false;
    emit("restored");
  } catch (e) {
    toast.error("還原失敗", { description: e instanceof IpcError ? e.message : undefined });
  } finally {
    restoring.value = false;
    confirming.value = false;
  }
}

function when(iso: string) {
  return new Date(iso).toLocaleString("zh-TW", { dateStyle: "short", timeStyle: "short" });
}
</script>

<template>
  <Dialog v-model:open="open">
    <DialogContent class="flex h-[80vh] flex-col gap-4 sm:max-w-5xl">
      <DialogHeader>
        <DialogTitle>版本記錄</DialogTitle>
        <DialogDescription>選一個保存的版本，和目前的逐字稿比較。保存的版本不會變動。</DialogDescription>
      </DialogHeader>
      <p v-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
      <div class="flex min-h-0 flex-1 gap-4">
        <ul class="w-60 shrink-0 overflow-y-auto border-r border-border pr-3" aria-label="版本">
          <template v-if="versions">
            <li v-for="v in versions" :key="v.id">
              <button
                type="button"
                class="flex w-full flex-col items-start gap-0.5 rounded-md px-2 py-2 text-left text-sm hover:bg-accent disabled:cursor-default disabled:hover:bg-transparent focus-visible:outline-2 focus-visible:outline-ring"
                :class="selected === v.id ? 'bg-accent' : ''"
                :disabled="v.isCurrent"
                :aria-pressed="selected === v.id"
                @click="selected = v.id"
              >
                <span class="flex items-center gap-1.5 font-medium">
                  第 {{ v.versionNo }} 版
                  <Badge v-if="v.isCurrent" variant="secondary" class="font-normal">目前</Badge>
                </span>
                <span class="text-xs text-muted-foreground">{{ VERSION_SOURCE_LABEL[v.source] }} · {{ when(v.createdAt) }}</span>
                <span v-if="v.note" class="text-xs">{{ v.note }}</span>
                <span v-if="v.edited" class="text-xs text-muted-foreground">修改過 {{ v.edited }} 段</span>
              </button>
            </li>
          </template>
          <template v-else>
            <Skeleton v-for="i in 3" :key="i" class="mb-2 h-14 w-full" />
          </template>
        </ul>

        <section class="flex min-w-0 flex-1 flex-col gap-3" aria-label="比較">
          <p v-if="versions && versions.length < 2" class="py-8 text-center text-sm text-muted-foreground">
            目前只有一個版本。按「建立版本」保存目前的內容，之後就能在這裡比較。
          </p>
          <template v-else-if="selectedVersion && currentVersion">
            <div class="flex flex-wrap items-center gap-3">
              <p class="text-sm">
                第 {{ selectedVersion.versionNo }} 版 → 目前（第 {{ currentVersion.versionNo }} 版）
              </p>
              <p v-if="other" class="text-xs text-muted-foreground">
                修改 {{ counts.changed }} 段<span v-if="counts.added">，新增 {{ counts.added }} 段</span><span v-if="counts.removed">，刪除 {{ counts.removed }} 段</span>
              </p>
              <label class="ml-auto flex items-center gap-1.5 text-xs">
                <input v-model="onlyChanges" type="checkbox" class="accent-primary" />只顯示差異
              </label>
              <template v-if="!confirming">
                <Button variant="outline" size="sm" @click="confirming = true">
                  <RotateCcw class="size-3.5" aria-hidden="true" />還原成這個版本
                </Button>
              </template>
              <template v-else>
                <span class="text-xs text-muted-foreground">目前的內容會先保存成一個版本。</span>
                <Button variant="ghost" size="sm" @click="confirming = false">取消</Button>
                <Button size="sm" :disabled="restoring" @click="restore">
                  <Loader2 v-if="restoring" class="size-3.5 animate-spin" aria-hidden="true" />確定還原
                </Button>
              </template>
            </div>

            <div v-if="loadingOther" class="flex flex-col gap-2">
              <Skeleton v-for="i in 5" :key="i" class="h-10 w-full" />
            </div>
            <p v-else-if="other && !shown.length" class="py-8 text-center text-sm text-muted-foreground">兩個版本的內容相同。</p>
            <ul v-else class="min-h-0 flex-1 divide-y divide-border overflow-y-auto pr-2">
              <li v-for="(r, i) in shown" :key="i" class="flex gap-3 py-2 text-sm">
                <span class="w-14 shrink-0 font-mono text-xs tabular-nums text-muted-foreground">{{ formatClock((r.b ?? r.a)!.startMs) }}</span>
                <span class="flex w-32 shrink-0 flex-col gap-0.5 text-xs">
                  <span v-if="r.speakerChanged" class="flex items-center gap-1 text-muted-foreground line-through">
                    <span class="size-2 rounded-full" :style="{ backgroundColor: speakerColor(who(r.a, speakersA)?.colorIndex) }" aria-hidden="true" />
                    {{ speakerName(who(r.a, speakersA)) }}
                  </span>
                  <span class="flex items-center gap-1 font-medium">
                    <span
                      class="size-2 rounded-full"
                      :style="{ backgroundColor: speakerColor((r.b ? who(r.b, speakersB) : who(r.a, speakersA))?.colorIndex) }"
                      aria-hidden="true"
                    />
                    {{ r.b ? speakerName(who(r.b, speakersB)) : speakerName(who(r.a, speakersA)) }}
                  </span>
                </span>
                <p class="selectable min-w-0 flex-1 whitespace-pre-wrap leading-relaxed">
                  <Badge v-if="r.kind === 'added'" variant="outline" class="mr-1.5 text-success">新增</Badge>
                  <Badge v-else-if="r.kind === 'removed'" variant="outline" class="mr-1.5 text-destructive">刪除</Badge>
                  <template v-if="r.textChanged">
                    <span
                      v-for="(p, k) in diffText(r.a ? displayText(r.a) : '', r.b ? displayText(r.b) : '')"
                      :key="k"
                      :class="p.op === 'del' ? 'bg-destructive/15 text-destructive line-through' : p.op === 'ins' ? 'bg-success/15 text-success' : ''"
                    >{{ p.text }}</span>
                  </template>
                  <template v-else>{{ displayText((r.b ?? r.a)!) }}</template>
                </p>
              </li>
            </ul>
          </template>
        </section>
      </div>
    </DialogContent>
  </Dialog>
</template>
