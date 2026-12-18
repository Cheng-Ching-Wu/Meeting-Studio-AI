<script setup lang="ts">
// Meeting recording (F-04): microphone and system audio as separate tracks.
// The recording itself runs in the backend; this page starts and controls
// it, and shows the live state mirrored by the recording store.
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { toast } from "vue-sonner";
import { AlertTriangle, Circle, Headphones, Loader2, Mic, Pause, Play, RefreshCw, Square, Trash2, Volume2, XCircle } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import LevelMeter from "@/components/recording/LevelMeter.vue";
import MiniWindowButton from "@/components/mini/MiniWindowButton.vue";
import Waveform from "@/components/recording/Waveform.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Progress } from "@/components/ui/progress";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { formatBytes, formatClock, formatDurationLong } from "@/lib/format";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { isActive, stageLabel, STATUS_LABEL } from "@/lib/jobs";
import {
  availableChoice,
  choiceFromKey,
  choiceFromSetting,
  choiceKey,
  hoursLeft,
  TRACK_LABEL,
  TYPICAL_TRACK_BYTES_PER_HOUR,
} from "@/lib/recording";
import { formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";
import { useJobsStore } from "@/stores/jobs";
import { useRecordingStore } from "@/stores/recording";
import type { DeviceList, MonitorFailure, RecordingSession, RecordingStopReport, RecordingTrack } from "@/types/backend";

const rec = useRecordingStore();
const cloudAsr = useCloudAsrStore();
/** What happens to the recording once it is finalized, when auto-transcribe meets cloud mode. */
const autoUploadNotice = computed(() => {
  if (cloudAsr.autoWaiting) return { warn: true, text: "錄完不會自動上傳：自動辨識在雲端模式下還沒取得同意，請到系統設定確認，或錄完到會議頁按「開始辨識」。" };
  if (!cloudAsr.autoUpload) return null;
  const usd = cloudAsr.estimate(3_600_000, cloudAsr.status?.recordingLanguage);
  const price = usd === null ? "" : `（每小時約 ${formatUsd(usd)}）`;
  return { warn: false, text: `錄完會自動上傳到 ${cloudAsr.provider?.name ?? "雲端服務"} 辨識${price}。` };
});
const jobs = useJobsStore();
const router = useRouter();
const TRACKS: RecordingTrack[] = ["mic", "system"];
const SETTING_KEY: Record<RecordingTrack, string> = { mic: "recording.mic_device", system: "recording.system_device" };

const devices = ref<DeviceList | null>(null);
const choice = ref<Record<RecordingTrack, string>>({ mic: "default", system: "default" });
const consentReminder = ref(true);
const freeBytes = ref<number | null>(null);
const monitorFailures = ref<MonitorFailure[]>([]);
const loading = ref(true);
const busy = ref(false);
const consentOpen = ref(false);
const dontRemind = ref(false);
const stopOpen = ref(false);
const lastReport = ref<RecordingStopReport | null>(null);
const discardTarget = ref<RecordingSession | null>(null);

function message(e: unknown, fallback: string) {
  return e instanceof IpcError ? e.message : fallback;
}

function deviceOptions(track: RecordingTrack) {
  const list = track === "mic" ? devices.value?.microphones : devices.value?.outputs;
  return list ?? [];
}

function defaultName(track: RecordingTrack) {
  return deviceOptions(track).find((d) => d.isDefault)?.name ?? "無";
}

const selectedTracks = computed(() => TRACKS.filter((t) => choice.value[t] !== "none"));
const estimate = computed(() => hoursLeft(freeBytes.value, selectedTracks.value.length * TYPICAL_TRACK_BYTES_PER_HOUR));

async function loadDevices() {
  try {
    devices.value = await ipc.recordingDevices();
  } catch (e) {
    toast.error(message(e, "無法讀取錄音裝置"));
  }
}

async function load() {
  if (!inTauri()) return;
  loading.value = true;
  const [settings, info] = await Promise.all([ipc.settingsGetAll().catch(() => ({}) as Record<string, unknown>), ipc.appInfo().catch(() => null)]);
  freeBytes.value = info?.dataFreeBytes ?? null;
  consentReminder.value = settings["recording.consent_reminder"] !== false;
  await loadDevices();
  for (const t of TRACKS) {
    const stored = SETTING_KEY[t] in settings ? choiceFromSetting(settings[SETTING_KEY[t]]) : { kind: "default" as const };
    choice.value[t] = choiceKey(availableChoice(stored, t, devices.value));
  }
  loading.value = false;
  await rec.refreshPending();
  await cloudAsr.refresh().catch(() => {});
}

/** Live levels for the chosen devices while not recording. */
async function restartMonitor() {
  if (!inTauri() || rec.active || loading.value) return;
  try {
    monitorFailures.value = await ipc.recordingMonitorStart(choiceFromKey(choice.value.mic), choiceFromKey(choice.value.system));
  } catch {
    monitorFailures.value = [];
  }
}

watch(
  () => [choice.value.mic, choice.value.system],
  async ([mic, system], old) => {
    if (loading.value) return;
    if (old) {
      for (const [i, t] of TRACKS.entries()) {
        if ([mic, system][i] !== old[i]) await ipc.settingsSet(SETTING_KEY[t], choiceFromKey(choice.value[t])).catch(() => {});
      }
    }
    await restartMonitor();
  },
);

watch(
  () => rec.active,
  (active) => {
    if (!active) void restartMonitor();
  },
);

onMounted(async () => {
  await load();
  await restartMonitor();
});
onBeforeUnmount(() => {
  if (inTauri()) void ipc.recordingMonitorStop().catch(() => {});
});

function monitorLevel(t: RecordingTrack) {
  return rec.monitor.find((m) => m.track === t);
}

function monitorFailure(t: RecordingTrack) {
  return monitorFailures.value.find((f) => f.track === t);
}

function requestStart() {
  if (!selectedTracks.value.length) {
    toast.error("請至少選擇一個要錄的音軌");
    return;
  }
  if (consentReminder.value) {
    dontRemind.value = false;
    consentOpen.value = true;
  } else void start();
}

async function start() {
  consentOpen.value = false;
  if (dontRemind.value) {
    consentReminder.value = false;
    await ipc.settingsSet("recording.consent_reminder", false).catch(() => {});
  }
  busy.value = true;
  lastReport.value = null;
  try {
    rec.apply(await ipc.recordingStart({ mic: choiceFromKey(choice.value.mic), system: choiceFromKey(choice.value.system) }));
  } catch (e) {
    toast.error(message(e, "無法開始錄音"));
    await restartMonitor();
  } finally {
    busy.value = false;
  }
}

async function togglePause() {
  if (!rec.view) return;
  busy.value = true;
  try {
    rec.apply(rec.view.paused ? await ipc.recordingResume() : await ipc.recordingPause());
  } catch (e) {
    toast.error(message(e, rec.view?.paused ? "無法繼續錄音" : "無法暫停"));
    // A device that could not be reopened may now be listed differently.
    await loadDevices();
  } finally {
    busy.value = false;
  }
}

async function stop() {
  stopOpen.value = false;
  busy.value = true;
  try {
    const report = await ipc.recordingStop();
    lastReport.value = report;
    rec.finalizeJobId = report.job?.id ?? null;
    rec.apply(null);
    await rec.refreshPending();
  } catch (e) {
    toast.error(message(e, "無法停止錄音"));
  } finally {
    busy.value = false;
  }
}

async function recover(s: RecordingSession) {
  try {
    lastReport.value = null;
    rec.finalizeJobId = (await ipc.recordingFinalize(s.id)).id;
    await rec.refreshPending();
  } catch (e) {
    toast.error(message(e, "無法恢復這段錄音"));
  }
}

// -- finalize: mix the tracks and create the meeting -------------------------
const finalizeJob = computed(() => jobs.jobs.find((j) => j.id === rec.finalizeJobId) ?? null);
watch(
  () => finalizeJob.value?.status,
  (status) => {
    const job = finalizeJob.value;
    if (!job || !status || isActive(job)) return;
    void rec.refreshPending();
    // Not while a new recording runs: that one would lose this page.
    if (status === "succeeded" && job.meetingId && !rec.active) {
      rec.finalizeJobId = null;
      lastReport.value = null;
      void router.push({ name: "meeting", params: { id: job.meetingId } });
    }
  },
);

function dismissFinalize() {
  rec.finalizeJobId = null;
  lastReport.value = null;
}

async function discard() {
  const s = discardTarget.value;
  discardTarget.value = null;
  if (!s) return;
  try {
    await ipc.recordingDiscard(s.id);
    toast.success("已捨棄錄音");
  } catch (e) {
    toast.error(message(e, "無法捨棄這段錄音"));
  }
  await rec.refreshPending();
}

function sessionLabel(s: RecordingSession) {
  return new Date(s.startedAt).toLocaleString("zh-TW", { dateStyle: "medium", timeStyle: "short" });
}

function problemsOf(t: { droppedPackets: number; xruns: number; stats: { gaps: number } }) {
  const parts = [];
  if (t.droppedPackets) parts.push(`遺失 ${t.droppedPackets} 個封包`);
  if (t.xruns) parts.push(`裝置中斷 ${t.xruns} 次`);
  return parts.join("、");
}
</script>

<template>
  <div class="flex flex-col">
    <PageHeader title="會議錄音" description="分別錄下自己的聲音（麥克風）和電腦播出的聲音（系統音訊）。錄音在背景進行，切換頁面不會中斷。">
      <template #actions><MiniWindowButton v-if="rec.active" /></template>
    </PageHeader>

    <div class="flex max-w-4xl flex-col gap-6 px-8 py-6">
      <p
        v-if="autoUploadNotice"
        class="text-sm"
        :class="autoUploadNotice.warn ? 'text-warning' : 'text-muted-foreground'"
        role="status"
      >
        {{ autoUploadNotice.text }}
      </p>
      <!-- Recording in progress -->
      <template v-if="rec.view">
        <Card>
          <CardContent class="flex flex-col gap-6 pt-6">
            <div class="flex items-center gap-4">
              <span
                class="flex items-center gap-2 text-sm font-medium"
                :class="rec.view.paused ? 'text-warning' : 'text-destructive'"
              >
                <Circle class="size-3 fill-current" :class="rec.view.paused ? '' : 'animate-pulse'" aria-hidden="true" />
                {{ rec.view.paused ? "已暫停" : "錄音中" }}
              </span>
              <span class="font-mono text-4xl font-semibold tabular-nums" role="timer" aria-live="off">
                {{ formatClock(rec.view.recordedMs) }}
              </span>
              <div class="ml-auto flex gap-2">
                <Button variant="outline" :disabled="busy" @click="togglePause">
                  <Loader2 v-if="busy" class="size-4 animate-spin" aria-hidden="true" />
                  <Play v-else-if="rec.view.paused" class="size-4" aria-hidden="true" />
                  <Pause v-else class="size-4" aria-hidden="true" />
                  {{ rec.view.paused ? "繼續" : "暫停" }}
                </Button>
                <Button variant="destructive" :disabled="busy" @click="stopOpen = true">
                  <Square class="size-4" aria-hidden="true" />
                  停止
                </Button>
              </div>
            </div>

            <div
              v-if="rec.view.interruption"
              class="flex gap-3 rounded-md border border-warning/50 bg-warning/10 p-3 text-sm"
              role="alert"
            >
              <AlertTriangle class="mt-0.5 size-4 shrink-0 text-warning" aria-hidden="true" />
              <div class="flex flex-col gap-1">
                <p class="font-medium">裝置中斷，錄音已自動暫停</p>
                <p v-for="line in rec.view.interruption.message.split('\n')" :key="line" class="text-muted-foreground">{{ line }}</p>
              </div>
            </div>

            <ul v-if="rec.warnings.length || rec.view.diskLow" class="flex flex-col gap-1.5 text-sm" role="status">
              <li v-for="w in rec.warnings" :key="w" class="flex items-start gap-2 text-warning">
                <AlertTriangle class="mt-0.5 size-4 shrink-0" aria-hidden="true" />{{ w }}
              </li>
              <li v-if="rec.view.diskLow" class="flex items-start gap-2 text-warning">
                <AlertTriangle class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                資料磁碟只剩 {{ formatBytes(rec.view.diskFreeBytes) }}。低於 300 MB 時會自動停止錄音並保留已錄的內容。
              </li>
            </ul>

            <div v-for="t in rec.view.tracks" :key="t.track" class="flex flex-col gap-2">
              <div class="flex items-baseline gap-2 text-sm">
                <component :is="t.track === 'mic' ? Mic : Volume2" class="size-4 self-center" aria-hidden="true" />
                <span class="font-medium">{{ TRACK_LABEL[t.track] }}</span>
                <span class="truncate text-muted-foreground">{{ t.device.name }}</span>
                <Badge v-if="t.deviceLost" variant="outline" class="border-warning text-warning">已中斷</Badge>
                <span class="ml-auto shrink-0 text-xs text-muted-foreground">
                  {{ t.sampleRate / 1000 }} kHz · {{ t.channels }} 聲道
                  <template v-if="problemsOf(t)"> · <span class="text-warning">{{ problemsOf(t) }}</span></template>
                </span>
              </div>
              <Waveform :points="rec.wave[t.track]" :label="TRACK_LABEL[t.track]" />
              <LevelMeter :peak="t.peak" :rms="t.rms" :label="`${TRACK_LABEL[t.track]}音量`" :disabled="rec.view.paused" />
              <p v-if="t.error" class="text-sm text-destructive">寫入失敗：{{ t.error }}</p>
            </div>
          </CardContent>
        </Card>
      </template>

      <!-- Not recording: choose devices -->
      <template v-else>
        <Card v-if="finalizeJob" :class="finalizeJob.status === 'failed' ? 'border-destructive/40' : ''">
          <CardContent class="flex flex-col gap-3 pt-6" :role="finalizeJob.status === 'failed' ? 'alert' : 'status'">
            <p class="flex items-center gap-2 text-sm font-medium">
              <Loader2 v-if="isActive(finalizeJob)" class="size-4 animate-spin text-primary" aria-hidden="true" />
              <XCircle v-else-if="finalizeJob.status !== 'succeeded'" class="size-4 text-destructive" aria-hidden="true" />
              <template v-if="isActive(finalizeJob)">
                正在整理錄音<template v-if="lastReport">（{{ formatDurationLong(lastReport.recordedMs) }}）</template>
              </template>
              <template v-else>整理錄音{{ STATUS_LABEL[finalizeJob.status] }}</template>
            </p>
            <template v-if="isActive(finalizeJob)">
              <Progress
                v-if="finalizeJob.status === 'running' && finalizeJob.progress !== null"
                :model-value="finalizeJob.progress * 100"
                class="h-1.5"
                aria-label="整理錄音進度"
              />
              <p class="text-xs text-muted-foreground">
                {{ finalizeJob.status === "queued" ? "等待其他作業完成" : stageLabel(finalizeJob.stage) }}。
                合併兩軌、校正時間差並建立會議，完成後會自動開啟。
              </p>
              <div class="flex justify-end">
                <Button variant="ghost" size="sm" @click="jobs.cancel(finalizeJob)">取消</Button>
              </div>
            </template>
            <div v-else-if="finalizeJob.status === 'succeeded'" class="flex justify-end gap-2">
              <Button variant="ghost" size="sm" @click="dismissFinalize">關閉</Button>
              <Button
                v-if="finalizeJob.meetingId"
                size="sm"
                @click="router.push({ name: 'meeting', params: { id: finalizeJob.meetingId } }).then(dismissFinalize)"
              >
                開啟會議
              </Button>
            </div>
            <template v-else>
              <p v-if="finalizeJob.errorMessage && finalizeJob.status !== 'cancelled'" class="text-sm text-destructive">
                {{ finalizeJob.errorMessage }}
              </p>
              <p class="text-xs text-muted-foreground">錄音檔仍保留，可以在下方「未完成的錄音」重試或捨棄。</p>
              <div class="flex justify-end">
                <Button variant="ghost" size="sm" @click="dismissFinalize">關閉</Button>
              </div>
            </template>
          </CardContent>
        </Card>
        <Card v-else-if="lastReport" class="border-warning/40">
          <CardHeader>
            <CardTitle class="text-base">錄音已儲存（{{ formatDurationLong(lastReport.recordedMs) }}）</CardTitle>
            <CardDescription>無法開始整理錄音，請在下方「未完成的錄音」按「恢復」重試。</CardDescription>
          </CardHeader>
        </Card>

        <Card>
          <CardHeader class="flex flex-row items-start justify-between gap-4">
            <div>
              <CardTitle class="text-base">錄音裝置</CardTitle>
              <CardDescription>對著麥克風說話、播一段聲音，確認音量計有反應。</CardDescription>
            </div>
            <Button variant="ghost" size="sm" :disabled="loading" @click="loadDevices().then(restartMonitor)">
              <RefreshCw class="size-4" aria-hidden="true" />
              重新整理
            </Button>
          </CardHeader>
          <CardContent class="flex flex-col gap-5">
            <div v-for="t in TRACKS" :key="t" class="grid grid-cols-[8rem_minmax(0,1fr)] items-center gap-x-4 gap-y-2">
              <label :for="`device-${t}`" class="flex items-center gap-2 text-sm font-medium">
                <component :is="t === 'mic' ? Mic : Volume2" class="size-4" aria-hidden="true" />
                {{ TRACK_LABEL[t] }}
              </label>
              <Select v-model="choice[t]" :disabled="loading">
                <SelectTrigger :id="`device-${t}`" class="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="default">Windows 預設（{{ defaultName(t) }}）</SelectItem>
                  <SelectItem v-for="d in deviceOptions(t)" :key="d.id" :value="`id:${d.id}`">{{ d.name }}</SelectItem>
                  <SelectItem value="none">不錄這一軌</SelectItem>
                </SelectContent>
              </Select>
              <span />
              <p v-if="monitorFailure(t)" class="text-sm text-destructive">{{ monitorFailure(t)!.message }}</p>
              <LevelMeter
                v-else
                :peak="monitorLevel(t)?.peak ?? 0"
                :rms="monitorLevel(t)?.rms ?? 0"
                :label="`${TRACK_LABEL[t]}試聽音量`"
                :disabled="choice[t] === 'none'"
              />
            </div>

            <p class="flex items-start gap-2 text-sm text-muted-foreground">
              <Headphones class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
              建議戴耳機。用喇叭外放時，麥克風會再錄到對方的聲音，逐字稿可能重複，講者也可能被分錯。
            </p>
            <p v-if="choice.system !== 'none'" class="text-sm text-muted-foreground">
              系統音訊錄的是所選輸出裝置播出的所有聲音，包括通知音。受版權保護的影音可能錄到靜音。
            </p>

            <div class="flex items-center gap-4 border-t border-border pt-5">
              <Button size="lg" :disabled="busy || loading || !selectedTracks.length" @click="requestStart">
                <Loader2 v-if="busy" class="size-4 animate-spin" aria-hidden="true" />
                <Circle v-else class="size-4 fill-current text-destructive" aria-hidden="true" />
                開始錄音
              </Button>
              <span v-if="estimate !== null" class="text-sm" :class="estimate < 2 ? 'text-warning' : 'text-muted-foreground'">
                剩餘空間 {{ formatBytes(freeBytes) }}，約可錄 {{ estimate >= 10 ? "10 小時以上" : `${estimate.toFixed(1)} 小時` }}
                <template v-if="estimate < 2">，不足 2 小時</template>
              </span>
            </div>
          </CardContent>
        </Card>
      </template>

      <Card v-if="rec.pending.length">
        <CardHeader>
          <CardTitle class="text-base">未完成的錄音</CardTitle>
          <CardDescription>整理失敗，或因程式結束、斷電而中斷的錄音。「恢復」會修復錄音檔並整理成會議。</CardDescription>
        </CardHeader>
        <CardContent>
          <ul class="divide-y divide-border">
            <li v-for="s in rec.pending" :key="s.id" class="flex items-center gap-3 py-2.5 text-sm">
              <span>{{ sessionLabel(s) }}</span>
              <span class="text-muted-foreground">約 {{ formatDurationLong(s.recordedMs) }}</span>
              <span v-if="s.errorMessage" class="min-w-0 truncate text-xs text-destructive" :title="s.errorMessage">{{ s.errorMessage }}</span>
              <div class="ml-auto flex shrink-0 gap-2">
                <Button variant="outline" size="sm" @click="recover(s)">恢復</Button>
                <Button variant="ghost" size="sm" class="text-destructive" @click="discardTarget = s">
                  <Trash2 class="size-4" aria-hidden="true" />
                  捨棄
                </Button>
              </div>
            </li>
          </ul>
        </CardContent>
      </Card>
    </div>

    <Dialog v-model:open="consentOpen">
      <DialogContent class="max-w-md">
        <DialogHeader>
          <DialogTitle>開始錄音前</DialogTitle>
          <DialogDescription>請確認所有與會者都知道並同意錄音。</DialogDescription>
        </DialogHeader>
        <label class="flex items-center gap-2 text-sm">
          <input v-model="dontRemind" type="checkbox" class="accent-primary" />
          不再提醒（可在設定中重新開啟）
        </label>
        <DialogFooter>
          <Button variant="outline" @click="consentOpen = false">取消</Button>
          <Button @click="start">已取得同意，開始錄音</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>

    <Dialog v-model:open="stopOpen">
      <DialogContent class="max-w-md">
        <DialogHeader>
          <DialogTitle>停止錄音？</DialogTitle>
          <DialogDescription>停止後不能接著錄。已錄的內容會保留。</DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="outline" @click="stopOpen = false">繼續錄音</Button>
          <Button variant="destructive" @click="stop">停止錄音</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>

    <Dialog :open="!!discardTarget" @update:open="(v: boolean) => !v && (discardTarget = null)">
      <DialogContent class="max-w-md">
        <DialogHeader>
          <DialogTitle>捨棄這段錄音？</DialogTitle>
          <DialogDescription>
            {{ discardTarget ? `${sessionLabel(discardTarget)}，約 ${formatDurationLong(discardTarget.recordedMs)}。` : "" }}錄音檔會被刪除，無法復原。
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="outline" @click="discardTarget = null">取消</Button>
          <Button variant="destructive" @click="discard">捨棄</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>
</template>
