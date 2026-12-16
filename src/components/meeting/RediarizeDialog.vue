<script setup lang="ts">
// Run speaker diarization again (F-06), e.g. with the right number of
// speakers. The recognition already done is reused; the result is a new
// version built from it, and the current version is kept.
import { computed, ref, watch } from "vue";
import { toast } from "vue-sonner";
import { Loader2 } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { ipc, IpcError } from "@/lib/ipc";
import { speakerHint, speakerProblem, type SpeakerMode } from "@/lib/meetings";
import { formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";
import { useJobsStore } from "@/stores/jobs";

const props = defineProps<{
  meetingId: string;
  /** Speakers found now, as a starting point for the count. */
  speakerCount: number;
  /** The current version has edited text or named speakers. */
  hasChanges: boolean;
  /** Recognised in the cloud: no local recognition to reuse, so the whole meeting is recognised again. */
  cloud?: boolean;
  durationMs?: number | null;
  language?: string;
}>();
const cloudAsr = useCloudAsrStore();
const cost = computed(() => {
  const usd = props.durationMs ? cloudAsr.estimate(props.durationMs, props.language) : null;
  return usd === null ? "" : `，預估 ${formatUsd(usd)}（以服務商帳單為準）`;
});
const open = defineModel<boolean>("open", { required: true });

const jobs = useJobsStore();
const mode = ref<SpeakerMode>("exact");
const count = ref<number | undefined>();
const min = ref<number | undefined>();
const max = ref<number | undefined>();
const fields = () => [count.value ?? null, min.value ?? null, max.value ?? null] as const;
const problem = computed(() => speakerProblem(mode.value, ...fields()));
const starting = ref(false);

watch(open, (o) => {
  if (!o) return;
  if (props.cloud) void cloudAsr.refresh().catch(() => {});
  mode.value = "exact";
  count.value = props.speakerCount || undefined;
  min.value = undefined;
  max.value = undefined;
});

async function start() {
  if (problem.value || starting.value) return;
  starting.value = true;
  try {
    const job = await ipc.meetingRediarize(props.meetingId, speakerHint(mode.value, ...fields()));
    jobs.upsert(job);
    toast.success(props.cloud ? "已開始重新辨識整場" : "已開始重跑講者分離", { description: "完成後會產生新版本，目前的版本會保留。" });
    open.value = false;
  } catch (e) {
    toast.error("無法重跑講者分離", { description: e instanceof IpcError ? e.message : undefined });
  } finally {
    starting.value = false;
  }
}
</script>

<template>
  <Dialog v-model:open="open">
    <DialogContent class="sm:max-w-md">
      <DialogHeader>
        <DialogTitle>重跑講者分離</DialogTitle>
        <DialogDescription v-if="cloud">
          這場會議是用雲端辨識的，沒有可以沿用的本機中間結果，所以會用新的講者人數把整場重新上傳到 {{ cloudAsr.provider?.name ?? "雲端服務" }} 辨識，並重新計費{{ cost }}。
        </DialogDescription>
        <DialogDescription v-else>
          沿用已完成的語音辨識，只重新判斷誰在說話，再重新切段、指派講者。講者人數判斷錯時特別有用。
        </DialogDescription>
      </DialogHeader>

      <div class="flex flex-col gap-1.5">
        <Label class="text-xs">講者人數</Label>
        <div class="flex items-center gap-2">
          <Select v-model="mode">
            <SelectTrigger class="w-36" aria-label="講者人數設定方式"><SelectValue /></SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">自動判斷</SelectItem>
              <SelectItem value="exact">指定人數</SelectItem>
              <SelectItem value="range">指定範圍</SelectItem>
            </SelectContent>
          </Select>
          <Input v-if="mode === 'exact'" v-model.number="count" type="number" min="1" max="50" class="w-20" aria-label="講者人數" />
          <template v-else-if="mode === 'range'">
            <Input v-model.number="min" type="number" min="1" max="50" class="w-20" aria-label="最少講者人數" placeholder="最少" />
            <span class="text-xs text-muted-foreground">到</span>
            <Input v-model.number="max" type="number" min="1" max="50" class="w-20" aria-label="最多講者人數" placeholder="最多" />
          </template>
        </div>
        <p v-if="problem && mode !== 'auto'" role="alert" class="text-xs text-destructive">{{ problem }}</p>
      </div>

      <p class="text-xs text-muted-foreground">
        在背景執行，約需要錄音長度的幾分之一。<template v-if="cloud">文字也會重新辨識，可能和目前版本略有不同。</template>新版本的講者會重新命名為講者 A、B……
        <span v-if="hasChanges" class="text-warning">你在目前版本做的文字修改與講者名稱不會帶到新版本，但目前版本會完整保留，可在「版本記錄」查看或還原。</span>
      </p>

      <DialogFooter>
        <Button variant="ghost" @click="open = false">取消</Button>
        <Button :disabled="!!problem || starting" @click="start">
          <Loader2 v-if="starting" class="size-4 animate-spin" aria-hidden="true" />{{ cloud ? "上傳並重新辨識" : "開始" }}
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
