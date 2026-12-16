<script setup lang="ts">
// Recognise one segment's stretch again (F-05): a region flagged as
// possibly missed, or a segment heard in the wrong language. The result is
// shown first; only "取代" writes it, as a new version.
import { computed, ref, watch } from "vue";
import { toast } from "vue-sonner";
import { Loader2, Play } from "@lucide/vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { formatClock } from "@/lib/format";
import { ipc, IpcError } from "@/lib/ipc";
import { LANGUAGE_OPTIONS } from "@/lib/meetings";
import { displayText, segmentHint } from "@/lib/transcript";
import { formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";
import type { MeetingLanguage, NewSegment, RetranscribePreview, Segment } from "@/types/backend";

const props = defineProps<{
  meetingId: string;
  segment: Segment | null;
  /** The meeting's language: the default choice. */
  defaultLanguage: MeetingLanguage;
}>();
const open = defineModel<boolean>("open", { required: true });
const emit = defineEmits<{ applied: []; play: [startMs: number, endMs: number] }>();

const language = ref<MeetingLanguage>(props.defaultLanguage);
const cloudAsr = useCloudAsrStore();
/** Cloud mode sends the stretch to the provider, which bills it. */
const cloudNotice = computed(() => {
  const s = props.segment;
  if (!cloudAsr.cloudMode || !s) return null;
  const usd = cloudAsr.estimate(Math.max(0, s.endMs - s.startMs), language.value);
  const cost = usd === null ? "" : `，預估 ${formatUsd(usd)}`;
  return `這一段會上傳到 ${cloudAsr.provider?.name ?? "雲端服務"} 辨識，並依長度計費${cost}。`;
});
const running = ref(false);
const result = ref<RetranscribePreview | null>(null);
const error = ref<string | null>(null);
const applying = ref(false);
/** Guards against a result arriving for a dialog that was closed or reopened. */
let attempt = 0;

watch(open, (o) => {
  attempt++;
  if (!o) return;
  void cloudAsr.refresh().catch(() => {});
  language.value = props.defaultLanguage;
  result.value = null;
  error.value = null;
  running.value = false;
});

const original = computed(() => (props.segment ? displayText(props.segment) : ""));
const lengthLabel = computed(() => {
  const s = props.segment;
  if (!s) return "";
  return `${formatClock(s.startMs)}–${formatClock(s.endMs)}，約 ${Math.max(1, Math.round((s.endMs - s.startMs) / 1000))} 秒`;
});

function hint(n: NewSegment) {
  return props.segment ? segmentHint({ ...props.segment, flags: n.flags, avgLogprob: n.avgLogprob }) : null;
}

async function run() {
  const s = props.segment;
  if (!s || running.value) return;
  const mine = ++attempt;
  running.value = true;
  result.value = null;
  error.value = null;
  try {
    const r = await ipc.segmentRetranscribe(props.meetingId, s.id, language.value);
    if (mine === attempt) result.value = r;
  } catch (e) {
    if (mine === attempt) error.value = e instanceof IpcError ? e.message : "重新辨識失敗";
  } finally {
    if (mine === attempt) running.value = false;
  }
}

async function apply() {
  const r = result.value;
  if (!r || !r.segments.length || applying.value) return;
  applying.value = true;
  try {
    await ipc.segmentRetranscribeApply({ meetingId: props.meetingId, versionId: r.versionId, segmentId: r.segmentId, segments: r.segments });
    toast.success(r.segments.length > 1 ? `已取代為 ${r.segments.length} 段` : "已取代這一段", {
      description: "取代前的內容保存成一個版本，可在「版本記錄」查看。",
    });
    open.value = false;
    emit("applied");
  } catch (e) {
    toast.error("取代失敗", { description: e instanceof IpcError ? e.message : undefined });
  } finally {
    applying.value = false;
  }
}
</script>

<template>
  <Dialog v-model:open="open">
    <DialogContent v-if="segment" class="flex max-h-[80vh] flex-col gap-4 sm:max-w-2xl">
      <DialogHeader>
        <DialogTitle>重新辨識這一段</DialogTitle>
        <DialogDescription>
          只重新辨識 {{ lengthLabel }} 的聲音，不做語音偵測，適合「可能漏辨識」或語言判斷錯的段落。先看結果，確認後才會取代。
        </DialogDescription>
        <p v-if="cloudNotice" class="text-xs text-muted-foreground" role="status">{{ cloudNotice }}</p>
      </DialogHeader>

      <div class="flex flex-wrap items-end gap-3">
        <div class="flex flex-col gap-1.5">
          <Label for="retranscribe-language">語言</Label>
          <Select v-model="language" :disabled="running">
            <SelectTrigger id="retranscribe-language" class="w-44"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem v-for="o in LANGUAGE_OPTIONS" :key="o.value" :value="o.value">{{ o.label }}</SelectItem>
            </SelectContent>
          </Select>
        </div>
        <Button variant="outline" @click="emit('play', segment.startMs, segment.endMs)">
          <Play class="size-4" aria-hidden="true" />播放這一段
        </Button>
        <Button :disabled="running" @click="run">
          <Loader2 v-if="running" class="size-4 animate-spin" aria-hidden="true" />
          {{ result || error ? "再辨識一次" : cloudNotice ? "上傳並辨識" : "開始辨識" }}
        </Button>
      </div>

      <section class="flex flex-col gap-1">
        <h3 class="text-xs font-medium text-muted-foreground">目前的內容</h3>
        <p class="selectable whitespace-pre-wrap text-sm leading-relaxed" :class="original ? '' : 'italic text-muted-foreground'">
          {{ original || "（沒有文字）" }}
        </p>
        <p v-if="segment.isEdited" class="text-xs text-warning">你修改過這一段；取代後會改用新的辨識結果，修改過的內容仍保留在舊版本。</p>
      </section>

      <section class="flex min-h-0 flex-col gap-1" aria-live="polite">
        <h3 class="text-xs font-medium text-muted-foreground">新的辨識結果</h3>
        <p v-if="running" role="status" class="flex items-center gap-2 py-2 text-sm text-muted-foreground">
          <Loader2 class="size-4 animate-spin" aria-hidden="true" />{{ cloudNotice ? "上傳並辨識中，約需要十幾秒……" : "辨識中，載入模型可能需要十幾秒……" }}
        </p>
        <p v-else-if="error" role="alert" class="text-sm text-destructive">{{ error }}</p>
        <p v-else-if="!result" class="py-2 text-sm text-muted-foreground">選好語言後按「開始辨識」。</p>
        <p v-else-if="!result.segments.length" class="py-2 text-sm text-muted-foreground">
          還是沒有辨識出文字。可以換一種語言再試，或播放確認後直接手動輸入。
        </p>
        <ul v-else class="min-h-0 flex-1 divide-y divide-border overflow-y-auto pr-2">
          <li v-for="(n, i) in result.segments" :key="i" class="flex items-start gap-3 py-2 text-sm">
            <span class="w-14 shrink-0 pt-0.5 font-mono text-xs tabular-nums text-muted-foreground">{{ formatClock(n.startMs) }}</span>
            <div class="min-w-0 flex-1">
              <p class="selectable whitespace-pre-wrap leading-relaxed">{{ n.normalizedText }}</p>
              <Badge
                v-if="hint(n)"
                variant="outline"
                class="mt-1"
                :class="hint(n)!.tone === 'warning' ? 'border-warning/50 text-warning' : 'text-muted-foreground'"
              >
                {{ hint(n)!.label }}
              </Badge>
            </div>
          </li>
        </ul>
      </section>

      <DialogFooter>
        <Button variant="ghost" @click="open = false">取消</Button>
        <Button :disabled="!result?.segments.length || running || applying" @click="apply">
          <Loader2 v-if="applying" class="size-4 animate-spin" aria-hidden="true" />取代這一段
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
