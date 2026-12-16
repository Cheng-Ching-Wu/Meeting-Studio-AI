<script setup lang="ts">
// Import audio files as separate meetings or as one sequential recording.
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { RouterLink, useRouter } from "vue-router";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { toast } from "vue-sonner";
import { AlertTriangle, ArrowDown, ArrowUp, FileAudio, Loader2, Upload, X } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { formatBytes, formatClock } from "@/lib/format";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import {
  AUDIO_EXTENSIONS,
  compareAudioFileNames,
  hasAudioExtension,
  LANGUAGE_OPTIONS,
  parseTags,
  speakerHint,
  speakerProblem,
  SUMMARY_DETAIL_LABEL,
  titleFromFile,
  today,
  type SpeakerMode,
} from "@/lib/meetings";
import { useModelsStore } from "@/stores/models";
import { formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";
import type { AudioInspection, ChatGptModel, CloudSummaryModel, MeetingLanguage, SummaryDetailLevel, SummaryTemplate } from "@/types/backend";

const router = useRouter();
const models = useModelsStore();
/** Cloud transcription is on and has a key: no local model is needed. */
const cloudAsr = useCloudAsrStore();

interface PendingFile {
  key: number;
  path: string;
  fileName: string;
  state: "inspecting" | "ready" | "error" | "importing";
  inspection: AudioInspection | null;
  error: string | null;
  title: string;
  date: string;
  /** "mix" or a 0-based channel index as text (Select values are strings). */
  channel: string;
}

const files = ref<PendingFile[]>([]);
const mode = ref<"separate" | "merge" | "tracks">("separate");
/** One meeting from all the files: merged into one file, or kept as tracks. */
const merging = computed(() => files.value.length > 1 && mode.value !== "separate");
const manualOrder = ref(false);
const mergedTitle = ref("");
const mergedDate = ref(today());
const mergedChannel = ref("mix");
const defaultMergedTitle = computed(() => titleFromFile(files.value[0]?.fileName ?? ""));
const commonChannels = computed(() => {
  const channels = files.value[0]?.inspection?.channels;
  return channels && files.value.every((file) => file.inspection?.channels === channels) ? channels : 0;
});
const totalDuration = computed(() => files.value.reduce((sum, file) => sum + (file.inspection?.durationMs ?? 0), 0));
const hasDurations = computed(() => files.value.every((file) => file.inspection?.durationMs != null));
// Copies of the originals, the 16 kHz recognition WAV (32 bytes/ms) and,
// when merging into one file, the merged FLAC at most (96 bytes/ms).
const estimatedBytes = computed(() =>
  files.value.reduce((sum, file) => sum + (file.inspection?.sizeBytes ?? 0), 0) +
  totalDuration.value * (mode.value === "tracks" ? 32 : 128),
);
const duplicateHashes = computed(() => {
  const seen = new Set<string>();
  const duplicates = new Set<string>();
  for (const file of files.value) {
    const hash = file.inspection?.sha256;
    if (!hash) continue;
    if (seen.has(hash)) duplicates.add(hash);
    seen.add(hash);
  }
  return duplicates;
});
watch(commonChannels, () => { mergedChannel.value = "mix"; });
watch(() => files.value.length, (count) => {
  if (count < 2) mode.value = "separate";
  if (count === 0) {
    manualOrder.value = false;
    mergedTitle.value = "";
    mergedDate.value = today();
  }
});

function move(index: number, step: -1 | 1) {
  const reordered = [...files.value];
  const target = index + step;
  if (target < 0 || target >= reordered.length) return;
  [reordered[index]!, reordered[target]!] = [reordered[target]!, reordered[index]!];
  files.value = reordered;
  manualOrder.value = true;
}

const fileDateFormat = new Intl.DateTimeFormat("zh-TW", { dateStyle: "short", timeStyle: "short" });

let nextKey = 1;

async function add(paths: string[]) {
  if (busy.value) return;
  const fresh = [...new Set(paths)].filter((p) => !files.value.some((f) => f.path === p));
  for (const path of fresh) {
    const name = path.split(/[\\/]/).pop() ?? path;
    const item = reactive<PendingFile>({
      key: nextKey++,
      path,
      fileName: name,
      state: "inspecting",
      inspection: null,
      error: null,
      title: titleFromFile(name),
      date: today(),
      channel: "mix",
    });
    files.value.push(item);
    if (!hasAudioExtension(path)) {
      item.state = "error";
      item.error = "不支援這個音訊格式";
      continue;
    }
    ipc
      .audioInspect(path)
      .then((i) => {
        item.inspection = i;
        item.state = "ready";
      })
      .catch((e) => {
        item.error = e instanceof IpcError ? e.message : "無法讀取這個檔案";
        item.state = "error";
      });
  }
  if (!manualOrder.value) files.value.sort((a, b) => compareAudioFileNames(a.fileName, b.fileName));
}

async function pick() {
  const picked = await open({
    multiple: true,
    directory: false,
    title: "選擇會議錄音",
    filters: [{ name: "音訊檔", extensions: AUDIO_EXTENSIONS }],
  });
  if (picked) await add(Array.isArray(picked) ? picked : [picked]);
}

function remove(f: PendingFile) {
  files.value = files.value.filter((x) => x.key !== f.key);
}

// Drag and drop from Explorer: the window reports the dropped paths.
const dragging = ref(false);
let unlisten: UnlistenFn | null = null;
onMounted(async () => {
  models.start();
  if (!inTauri()) return;
  void loadTemplates();
  void loadCloudSummary();
  void cloudAsr.refresh().catch(() => {});
  unlisten = await getCurrentWebview().onDragDropEvent((e) => {
    const p = e.payload;
    if (p.type === "enter" || p.type === "over") dragging.value = true;
    else if (p.type === "leave") dragging.value = false;
    else if (p.type === "drop") {
      dragging.value = false;
      void add(p.paths);
    }
  });
});
onBeforeUnmount(() => unlisten?.());

// -- options shared by every file -------------------------------------------
const language = ref<MeetingLanguage>("zh");
const speakerMode = ref<SpeakerMode>("auto");
// Number inputs give undefined when empty.
const speakerCount = ref<number | undefined>();
const speakerMin = ref<number | undefined>();
const speakerMax = ref<number | undefined>();
const speakerFields = () => [speakerCount.value ?? null, speakerMin.value ?? null, speakerMax.value ?? null] as const;
const tagsText = ref("");
const device = ref<"default" | "cuda" | "cpu">("default");
const automaticSummary = ref(false);
const summaryModel = ref("");
const summaryTemplates = ref<SummaryTemplate[]>([]);
const summaryTemplateId = ref("");
const templateError = ref<string | null>(null);
const summaryDetail = ref<SummaryDetailLevel>("standard");
async function loadTemplates() {
  templateError.value = null;
  try {
    const list = await ipc.templatesList();
    summaryTemplates.value = list;
    summaryTemplateId.value = (list.find((template) => template.isDefault) ?? list[0])?.id ?? "";
  } catch (e) {
    templateError.value = e instanceof IpcError ? e.message : "無法讀取摘要範本";
  }
}
watch(summaryTemplateId, (id) => {
  const template = summaryTemplates.value.find((item) => item.id === id);
  if (template) summaryDetail.value = template.detailLevel;
});
// Automatic summaries run on a local Ollama model, a cloud model with a key, or a
// ChatGPT plan (docs/CLOUD_DEFAULT_PLAN.md 4.4). A cloud one sends the transcript
// without the per-summary confirmation, so it needs the consent first.
const cloudSummaryModels = ref<CloudSummaryModel[]>([]);
const chatgptSummaryModels = ref<ChatGptModel[]>([]);
const summaryConsent = ref(false);
async function loadCloudSummary() {
  const [cloud, chatgpt, settings] = await Promise.all([
    ipc.cloudModelsList().catch(() => [] as CloudSummaryModel[]),
    ipc.chatgptModels().catch(() => [] as ChatGptModel[]),
    ipc.settingsGetAll().catch(() => ({}) as Record<string, unknown>),
  ]);
  cloudSummaryModels.value = cloud.filter((model) => model.hasKey);
  chatgptSummaryModels.value = chatgpt;
  summaryConsent.value = settings["cloud_summary.auto_consent"] === true;
}
const summaryGroups = computed(() => [
  { label: "本機 Ollama", models: models.summaryModels.map((m) => ({ id: m.id, name: m.name })) },
  { label: "雲端", models: cloudSummaryModels.value.map((m) => ({ id: m.id, name: m.name })) },
  { label: "ChatGPT 方案（實驗功能）", models: chatgptSummaryModels.value.map((m) => ({ id: m.id, name: m.name })) },
].filter((group) => group.models.length));
const summaryChoices = computed(() => summaryGroups.value.flatMap((group) => group.models));
const chosenSummary = computed(() => {
  if (summaryChoices.value.some((model) => model.id === summaryModel.value)) return summaryModel.value;
  // Without a local model running, the first cloud choice; in cloud mode, cloud first.
  const local = models.summaryModels.some((m) => m.id === models.defaultSummaryId) ? models.defaultSummaryId : "";
  const cloud = cloudSummaryModels.value[0]?.id ?? chatgptSummaryModels.value[0]?.id ?? "";
  return (cloudAsr.cloudMode ? cloud || local : local || cloud) || "";
});
const cloudSummaryChosen = computed(() =>
  automaticSummary.value && !!chosenSummary.value && !models.summaryModels.some((m) => m.id === chosenSummary.value),
);
const summaryServiceName = computed(() => {
  const id = chosenSummary.value;
  if (chatgptSummaryModels.value.some((m) => m.id === id)) return "ChatGPT";
  return cloudSummaryModels.value.find((m) => m.id === id)?.name ?? "雲端模型";
});

const asrModels = computed(() => models.models.filter((m) => m.kind === "asr" && (m.status === "ready" || m.status === "bundled")));
const asrModel = ref<string>("");
const chosenAsr = computed(() => asrModel.value || asrModels.value.find((m) => m.isDefault)?.id || asrModels.value[0]?.id || "");
// Cloud or local for this import; the global setting unless changed here.
const engineChoice = ref<"cloud" | "local" | null>(null);
const useCloud = computed(() => (engineChoice.value ?? (cloudAsr.cloudMode ? "cloud" : "local")) === "cloud");
/** Both ways can run, so the page offers the choice. */
const bothReady = computed(() => cloudAsr.configured && asrModels.value.length > 0);
const uploadNotice = computed(() => {
  const name = cloudAsr.provider?.name ?? "雲端服務";
  if (!hasDurations.value || !totalDuration.value) return `將上傳到 ${name}，檔案檢查完成後顯示預估金額。`;
  const usd = cloudAsr.estimate(totalDuration.value);
  const cost = usd === null ? "" : `，預估 ${formatUsd(usd)}（以服務商帳單為準）`;
  return `將上傳到 ${name}（約 ${formatClock(totalDuration.value)}${cost}）`;
});
const diarizationReady = computed(() =>
  models.models.some((m) => m.kind === "diarization" && (m.status === "ready" || m.status === "bundled")),
);

const speakerError = computed(() => speakerProblem(speakerMode.value, ...speakerFields()));
const ready = computed(() => files.value.filter((f) => f.state === "ready"));
const busy = ref(false);
const blocker = computed(() => {
  if (useCloud.value && !cloudAsr.configured) return "雲端語音辨識還沒有 API 金鑰，請到系統設定填入";
  if (!useCloud.value && !asrModels.value.length) return "還沒有可用的語音辨識模型";
  if (speakerError.value) return speakerError.value;
  if (automaticSummary.value && !chosenSummary.value) return "自動摘要需要本機 Ollama 模型，或已設定的雲端模型、ChatGPT 方案";
  if (automaticSummary.value && !summaryTemplateId.value) return templateError.value ?? "正在讀取摘要範本";
  if (merging.value) {
    if (files.value.length > 50) return "一場會議最多可合併 50 個音檔";
    if (files.value.some((f) => f.state === "error")) return "請移除無法讀取的音檔";
    if (files.value.some((f) => f.state === "inspecting")) return "等待檔案檢查完成";
    if (duplicateHashes.value.size) return "請移除本次選取中內容重複的音檔";
  }
  if (!ready.value.length) return files.value.length ? "等待檔案檢查完成" : "請先加入音訊檔";
  return null;
});

// The first upload (or every upload, if so set) is confirmed in a dialog.
const confirming = ref(false);
const summaryConsentOpen = ref(false);
async function requestStart() {
  if (blocker.value || busy.value) return;
  if (cloudSummaryChosen.value && !summaryConsent.value) {
    summaryConsentOpen.value = true;
    return;
  }
  if (useCloud.value && cloudAsr.needsConfirm) {
    confirming.value = true;
    return;
  }
  await start();
}
async function agreeSummaryConsent() {
  try {
    await ipc.settingsSet("cloud_summary.auto_consent", true);
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "設定沒有儲存");
    return;
  }
  summaryConsent.value = true;
  summaryConsentOpen.value = false;
  await requestStart();
}
async function confirmUpload() {
  confirming.value = false;
  try {
    await cloudAsr.markConfirmed();
  } catch {
    // Only decides whether to ask again next time.
  }
  await start();
}

async function start() {
  if (blocker.value || busy.value) return;
  busy.value = true;
  const tags = parseTags(tagsText.value);
  const autoSummary = automaticSummary.value ? {
    modelId: chosenSummary.value, detailLevel: summaryDetail.value, templateId: summaryTemplateId.value || undefined,
  } : undefined;
  const options = {
    tags,
    language: language.value,
    asrModel: useCloud.value ? null : chosenAsr.value || null,
    engine: (useCloud.value ? "cloud" : "local") as "cloud" | "local",
    speakers: speakerHint(speakerMode.value, ...speakerFields()),
    device: device.value === "default" ? null : device.value,
    autoSummary,
  };
  if (merging.value) {
    try {
      await ipc.meetingImportParts({
        ...options,
        paths: files.value.map((file) => file.path),
        layout: mode.value === "tracks" ? "tracks" : "merged",
        title: mergedTitle.value.trim() || defaultMergedTitle.value,
        meetingDate: mergedDate.value || null,
        channel: mergedChannel.value === "mix" ? null : Number(mergedChannel.value),
      });
      files.value = [];
      if (mode.value === "tracks") toast.success("已加入匯入佇列", { description: "複製完成後會建立會議並排入語音辨識。" });
      else toast.success("已加入合併佇列", { description: "合併完成後會建立會議並排入語音辨識。" });
      await router.push({ name: "history" });
    } catch (e) {
      toast.error(e instanceof IpcError ? e.message : "無法排入合併作業");
    } finally {
      busy.value = false;
    }
    return;
  }
  const created: string[] = [];
  for (const f of [...ready.value]) {
    f.state = "importing";
    try {
      const r = await ipc.meetingImport({
        path: f.path,
        title: f.title.trim() || null,
        meetingDate: f.date || null,
        ...options,
        channel: f.channel === "mix" ? null : Number(f.channel),
      });
      created.push(r.meetingId);
      remove(f);
    } catch (e) {
      f.state = "error";
      f.error = e instanceof IpcError ? e.message : "匯入失敗";
    }
  }
  busy.value = false;
  if (!created.length) return;
  toast.success(created.length === 1 ? "已加入辨識佇列" : `已加入 ${created.length} 場會議到辨識佇列`, {
    description: autoSummary ? "辨識完成後會自動排入摘要作業。" : "辨識在背景進行，完成時會通知。",
  });
  if (!files.value.length) {
    await router.push(created.length === 1 ? { name: "meeting", params: { id: created[0] } } : { name: "history" });
  }
}

function describe(i: AudioInspection): string {
  const parts = [(i.formatName.split(",")[0] ?? i.formatName).toUpperCase()];
  if (i.codec) parts.push(i.codec);
  if (i.durationMs != null) parts.push(formatClock(i.durationMs));
  parts.push(formatBytes(i.sizeBytes));
  if (i.sampleRate) parts.push(`${(i.sampleRate / 1000).toFixed(i.sampleRate % 1000 ? 1 : 0)} kHz`);
  if (i.channels) parts.push(i.channels === 1 ? "單聲道" : i.channels === 2 ? "立體聲" : `${i.channels} 聲道`);
  return parts.join(" · ");
}
</script>

<template>
  <div>
    <PageHeader title="新增會議" :description="useCloud ? '匯入錄音檔，用雲端服務辨識成繁體中文逐字稿。原始檔不會被修改。' : '匯入錄音檔，在本機辨識成繁體中文逐字稿。原始檔不會被修改。'" />

    <div class="flex max-w-4xl flex-col gap-6 px-8 py-6">
      <p v-if="!useCloud && !asrModels.length && models.models.length" role="alert" class="flex items-start gap-2 text-sm text-warning">
        <AlertTriangle class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
        <span>
          還沒有可用的語音辨識模型。請到
          <RouterLink :to="{ name: 'models' }" class="underline underline-offset-2">模型管理</RouterLink>
          下載一個。
        </span>
      </p>

      <section aria-labelledby="files-title" class="flex flex-col gap-3">
        <h2 id="files-title" class="text-sm font-medium">音訊檔</h2>
        <div
          class="flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-8 text-center transition-colors"
          :class="dragging ? 'border-primary bg-primary/5' : 'border-border'"
        >
          <Upload class="size-6 text-muted-foreground" aria-hidden="true" />
          <div>
            <p class="text-sm">拖曳音訊檔到這裡，或</p>
            <p class="mt-1 text-xs text-muted-foreground">{{ AUDIO_EXTENSIONS.map((e) => e.toUpperCase()).join("、") }}，可一次選多個</p>
          </div>
          <Button variant="outline" size="sm" :disabled="!inTauri() || busy" @click="pick">選擇檔案</Button>
        </div>

        <fieldset v-if="files.length > 1" :disabled="busy" class="grid gap-2 sm:grid-cols-3">
          <legend class="mb-2 text-sm font-medium">這些檔案要怎麼建立會議？</legend>
          <label class="flex cursor-pointer items-start gap-3 rounded-lg border p-3" :class="mode === 'separate' ? 'border-primary bg-accent/40' : 'border-border'">
            <input v-model="mode" type="radio" name="import-mode" value="separate" class="mt-1 accent-primary" />
            <span class="text-sm">每個檔案各自一場</span>
          </label>
          <label class="flex cursor-pointer items-start gap-3 rounded-lg border p-3" :class="mode === 'merge' ? 'border-primary bg-accent/40' : 'border-border'">
            <input v-model="mode" type="radio" name="import-mode" value="merge" class="mt-1 accent-primary" />
            <span class="text-sm">
              合併 · 產生合併音檔
              <span class="block text-xs text-muted-foreground">依清單順序接成一場，並保留各段原檔。</span>
            </span>
          </label>
          <label class="flex cursor-pointer items-start gap-3 rounded-lg border p-3" :class="mode === 'tracks' ? 'border-primary bg-accent/40' : 'border-border'">
            <input v-model="mode" type="radio" name="import-mode" value="tracks" class="mt-1 accent-primary" />
            <span class="text-sm">
              合併 · 分開保存為多個音軌
              <span class="block text-xs text-muted-foreground">依清單順序接成一場，各段分開保存，以多音軌播放。最省空間。</span>
            </span>
          </label>
        </fieldset>

        <ul v-if="files.length" class="divide-y divide-border rounded-lg border border-border bg-card">
          <li v-for="(f, index) in files" :key="f.key" class="flex flex-col gap-3 px-4 py-4">
            <div class="flex items-start gap-3">
              <FileAudio class="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
              <div class="min-w-0 flex-1">
                <p class="selectable truncate text-sm font-medium">{{ f.fileName }}</p>
                <p v-if="f.state === 'inspecting'" class="flex items-center gap-1.5 text-xs text-muted-foreground" role="status">
                  <Loader2 class="size-3 animate-spin" aria-hidden="true" />檢查檔案中…
                </p>
                <p v-else-if="f.inspection" class="text-xs text-muted-foreground">{{ describe(f.inspection) }}</p>
                <p v-if="files.length > 1 && f.inspection?.modifiedAt" class="text-xs text-muted-foreground">
                  修改時間 {{ fileDateFormat.format(new Date(f.inspection.modifiedAt)) }}
                </p>
                <p v-if="merging && f.inspection && duplicateHashes.has(f.inspection.sha256)" class="text-xs text-warning">
                  與本次選取的另一個檔案內容相同
                </p>
                <p v-if="f.error" role="alert" class="mt-1 text-xs text-destructive">{{ f.error }}</p>
                <p v-if="f.inspection?.duplicates.length" class="mt-1 flex items-start gap-1.5 text-xs text-warning">
                  <AlertTriangle class="mt-px size-3.5 shrink-0" aria-hidden="true" />
                  <span>
                    同一個檔案已經匯入過：
                    <template v-for="(d, i) in f.inspection.duplicates" :key="d.meetingId">
                      <span v-if="i">、</span>
                      <RouterLink :to="{ name: 'meeting', params: { id: d.meetingId } }" class="underline underline-offset-2">{{ d.title }}</RouterLink>
                    </template>
                    。仍可再匯入一次。
                  </span>
                </p>
              </div>
              <div v-if="files.length > 1" class="flex items-center gap-1">
                <Button variant="ghost" size="icon" class="size-7" :disabled="busy || index === 0" :aria-label="`上移 ${f.fileName}`" @click="move(index, -1)">
                  <ArrowUp class="size-3.5" aria-hidden="true" />
                </Button>
                <Button variant="ghost" size="icon" class="size-7" :disabled="busy || index === files.length - 1" :aria-label="`下移 ${f.fileName}`" @click="move(index, 1)">
                  <ArrowDown class="size-3.5" aria-hidden="true" />
                </Button>
              </div>
              <Button variant="ghost" size="icon" class="size-7" :disabled="busy" :aria-label="`移除 ${f.fileName}`" @click="remove(f)">
                <X class="size-3.5" aria-hidden="true" />
              </Button>
            </div>
            <div v-if="!merging && (f.state === 'ready' || f.state === 'importing')" class="grid grid-cols-[1fr_10rem] gap-3 pl-7" :class="(f.inspection?.channels ?? 1) > 1 ? 'grid-cols-[1fr_10rem_10rem]' : ''">
              <div class="flex flex-col gap-1.5">
                <Label :for="`title-${f.key}`" class="text-xs">會議名稱</Label>
                <Input :id="`title-${f.key}`" v-model="f.title" maxlength="200" />
              </div>
              <div class="flex flex-col gap-1.5">
                <Label :for="`date-${f.key}`" class="text-xs">會議日期</Label>
                <Input :id="`date-${f.key}`" v-model="f.date" type="date" />
              </div>
              <div v-if="(f.inspection?.channels ?? 1) > 1" class="flex flex-col gap-1.5">
                <Label class="text-xs">聲道</Label>
                <Select v-model="f.channel">
                  <SelectTrigger class="w-full" aria-label="辨識的聲道"><SelectValue /></SelectTrigger>
                  <SelectContent>
                    <SelectItem value="mix">全部聲道混合</SelectItem>
                    <SelectItem v-for="c in f.inspection!.channels!" :key="c" :value="String(c - 1)">只用第 {{ c }} 聲道</SelectItem>
                  </SelectContent>
                </Select>
              </div>
            </div>
          </li>
        </ul>

        <div v-if="merging" class="flex flex-col gap-3 rounded-lg border border-border bg-card p-4">
          <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>{{ files.length }} 段 · {{ hasDurations ? formatClock(totalDuration) : "長度待確認" }}</span>
            <span v-if="hasDurations">預估占用 {{ formatBytes(estimatedBytes) }}（{{ mode === "tracks" ? "含原檔與辨識音訊" : "含原檔、合併檔與辨識音訊" }}）</span>
          </div>
          <div v-if="hasDurations && totalDuration > 0" class="flex h-7 gap-px overflow-hidden rounded bg-border" aria-label="合併順序預覽">
            <span
              v-for="(f, index) in files" :key="f.key"
              class="flex min-w-0 items-center justify-center overflow-hidden bg-primary/15 text-xs text-foreground even:bg-primary/25"
              :style="{ flexGrow: f.inspection?.durationMs ?? 0, flexBasis: 0 }"
              :title="f.fileName"
            >{{ index + 1 }}</span>
          </div>
          <div class="grid gap-3 sm:grid-cols-[2fr_1fr_1fr]">
            <div class="flex flex-col gap-1.5">
              <Label for="merged-title" class="text-xs">會議名稱</Label>
              <Input id="merged-title" v-model="mergedTitle" :placeholder="defaultMergedTitle" maxlength="200" :disabled="busy" />
            </div>
            <div class="flex flex-col gap-1.5">
              <Label for="merged-date" class="text-xs">會議日期</Label>
              <Input id="merged-date" v-model="mergedDate" type="date" :disabled="busy" />
            </div>
            <div v-if="commonChannels > 1" class="flex flex-col gap-1.5">
              <Label for="merged-channel" class="text-xs">聲道</Label>
              <Select v-model="mergedChannel" :disabled="busy">
                <SelectTrigger id="merged-channel" class="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="mix">全部聲道混合</SelectItem>
                  <SelectItem v-for="c in commonChannels" :key="c" :value="String(c - 1)">只用第 {{ c }} 聲道</SelectItem>
                </SelectContent>
              </Select>
            </div>
          </div>
        </div>
      </section>

      <section aria-labelledby="options-title" class="flex flex-col gap-4">
        <div>
          <h2 id="options-title" class="text-sm font-medium">辨識設定</h2>
          <p class="text-xs text-muted-foreground">套用到這次加入的所有檔案。</p>
        </div>
        <div class="grid grid-cols-2 gap-4">
          <div class="flex flex-col gap-1.5">
            <Label class="text-xs">語言</Label>
            <Select v-model="language">
              <SelectTrigger class="w-full" aria-label="語言"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem v-for="o in LANGUAGE_OPTIONS" :key="o.value" :value="o.value">
                  {{ o.label }}<span v-if="o.hint" class="text-muted-foreground">（{{ o.hint }}）</span>
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div class="flex flex-col gap-1.5">
            <Label class="text-xs">語音辨識</Label>
            <Select
              v-if="bothReady"
              :model-value="useCloud ? 'cloud' : 'local'"
              @update:model-value="engineChoice = $event === 'cloud' ? 'cloud' : 'local'"
            >
              <SelectTrigger class="w-full" aria-label="辨識方式"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem value="cloud">雲端：{{ cloudAsr.provider?.name }}</SelectItem>
                <SelectItem value="local">本機模型</SelectItem>
              </SelectContent>
            </Select>
            <p v-if="useCloud && !bothReady" class="flex h-9 items-center text-sm" role="status">
              雲端：{{ cloudAsr.provider?.name }}<span class="ml-1 text-xs text-muted-foreground">（錄音會上傳處理）</span>
            </p>
          </div>
          <div v-if="!useCloud" class="flex flex-col gap-1.5">
            <Label class="text-xs">語音辨識模型</Label>
            <Select :model-value="chosenAsr" :disabled="!asrModels.length" @update:model-value="asrModel = String($event)">
              <SelectTrigger class="w-full" aria-label="語音辨識模型"><SelectValue placeholder="沒有可用的模型" /></SelectTrigger>
              <SelectContent>
                <SelectItem v-for="m in asrModels" :key="m.id" :value="m.id">{{ m.name }}<span v-if="m.isDefault" class="text-muted-foreground">（預設）</span></SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div class="flex flex-col gap-1.5">
            <Label class="text-xs">講者人數</Label>
            <div class="flex items-center gap-2">
              <Select v-model="speakerMode">
                <SelectTrigger class="w-36" aria-label="講者人數設定方式"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="auto">自動判斷</SelectItem>
                  <SelectItem value="exact">指定人數</SelectItem>
                  <SelectItem value="range">指定範圍</SelectItem>
                </SelectContent>
              </Select>
              <Input v-if="speakerMode === 'exact'" v-model.number="speakerCount" type="number" min="1" max="50" class="w-20" aria-label="講者人數" />
              <template v-else-if="speakerMode === 'range'">
                <Input v-model.number="speakerMin" type="number" min="1" max="50" class="w-20" aria-label="最少講者人數" placeholder="最少" />
                <span class="text-xs text-muted-foreground">到</span>
                <Input v-model.number="speakerMax" type="number" min="1" max="50" class="w-20" aria-label="最多講者人數" placeholder="最多" />
              </template>
            </div>
            <p v-if="speakerError && speakerMode !== 'auto'" role="alert" class="text-xs text-destructive">{{ speakerError }}</p>
            <p v-else-if="!useCloud && !diarizationReady && models.models.length" class="text-xs text-muted-foreground">
              講者分離模型尚未下載，逐字稿會只有一位講者。可到
              <RouterLink :to="{ name: 'models' }" class="underline underline-offset-2">模型管理</RouterLink>
              下載。
            </p>
          </div>
          <div v-if="!useCloud" class="flex flex-col gap-1.5">
            <Label class="text-xs">運算裝置</Label>
            <Select v-model="device">
              <SelectTrigger class="w-full" aria-label="運算裝置"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem value="default">依系統設定</SelectItem>
                <SelectItem value="cuda">GPU（CUDA）</SelectItem>
                <SelectItem value="cpu">CPU</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div class="col-span-2 flex flex-col gap-1.5">
            <Label for="tags" class="text-xs">標籤</Label>
            <Input id="tags" v-model="tagsText" placeholder="以逗號或頓號分隔，例如：週會、產品" />
          </div>
        </div>
      </section>

      <section aria-labelledby="auto-summary-title" class="flex flex-col gap-3 border-t border-border pt-4">
        <div class="flex items-start gap-3">
          <Switch id="auto-summary" v-model="automaticSummary" :disabled="busy" aria-describedby="auto-summary-description" />
          <div>
            <Label id="auto-summary-title" for="auto-summary">辨識完成後自動產生摘要</Label>
            <p id="auto-summary-description" class="mt-1 text-xs text-muted-foreground">
              套用到這次匯入的所有音訊。<template v-if="cloudSummaryChosen">辨識完成後會直接把逐字稿送到 {{ summaryServiceName }} 產生摘要，不再逐次確認。</template>
            </p>
          </div>
        </div>
        <div v-if="automaticSummary && summaryChoices.length" class="grid grid-cols-1 gap-4 sm:grid-cols-3">
          <div class="flex flex-col gap-1.5">
            <Label for="auto-summary-model" class="text-xs">摘要模型</Label>
            <Select :model-value="chosenSummary" :disabled="busy" @update:model-value="summaryModel = String($event)">
              <SelectTrigger id="auto-summary-model" class="w-full"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectGroup v-for="group in summaryGroups" :key="group.label">
                  <SelectLabel>{{ group.label }}</SelectLabel>
                  <SelectItem v-for="model in group.models" :key="model.id" :value="model.id">{{ model.name }}</SelectItem>
                </SelectGroup>
              </SelectContent>
            </Select>
          </div>
          <div v-if="summaryTemplates.length" class="flex flex-col gap-1.5">
            <Label for="auto-summary-template" class="text-xs">摘要範本</Label>
            <Select v-model="summaryTemplateId" :disabled="busy">
              <SelectTrigger id="auto-summary-template" class="w-full"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem v-for="item in summaryTemplates" :key="item.id" :value="item.id">{{ item.name }}</SelectItem>
              </SelectContent>
            </Select>
          </div>
          <div class="flex flex-col gap-1.5">
            <Label for="auto-summary-detail" class="text-xs">詳細程度</Label>
            <Select v-model="summaryDetail" :disabled="busy">
              <SelectTrigger id="auto-summary-detail" class="w-full"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem v-for="(label, level) in SUMMARY_DETAIL_LABEL" :key="level" :value="level">{{ label }}</SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>
        <div v-else-if="automaticSummary" class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <span>請在模型管理設定雲端摘要模型或 ChatGPT 方案，或啟動 Ollama 並安裝摘要模型。</span>
          <Button variant="outline" size="sm" :disabled="models.loading" @click="models.refresh(); loadCloudSummary()">重新檢查</Button>
        </div>
        <div v-if="automaticSummary && templateError" class="flex items-center gap-2">
          <p class="text-xs text-destructive" role="alert">{{ templateError }}</p>
          <Button variant="outline" size="sm" @click="loadTemplates">重新讀取範本</Button>
        </div>
      </section>

      <div class="flex flex-wrap items-center justify-end gap-3">
        <span v-if="blocker" class="text-xs text-muted-foreground">{{ blocker }}</span>
        <span v-else-if="useCloud" class="text-xs text-muted-foreground" role="status">{{ uploadNotice }}</span>
        <Button :disabled="!!blocker || busy" @click="requestStart">
          <Loader2 v-if="busy" class="size-4 animate-spin" aria-hidden="true" />
          {{ merging ? "開始合併與辨識" : ready.length > 1 ? `開始辨識（${ready.length} 個檔案）` : "開始辨識" }}
        </Button>
      </div>
    </div>

    <Dialog v-model:open="summaryConsentOpen">
      <DialogContent class="max-w-md">
        <DialogHeader>
          <DialogTitle>自動把逐字稿送去摘要？</DialogTitle>
          <DialogDescription>
            辨識完成後，逐字稿會直接送到 {{ summaryServiceName }} 產生摘要，不會再逐次確認要送出的內容。
          </DialogDescription>
        </DialogHeader>
        <ul class="list-disc space-y-1 pl-5 text-sm text-muted-foreground">
          <li>這個同意之後也適用於其他使用雲端模型的自動摘要。</li>
          <li>不想自動送出的話，請關閉自動摘要，或改選本機 Ollama 模型；之後可在會議頁手動產生摘要。</li>
        </ul>
        <DialogFooter>
          <Button variant="outline" @click="summaryConsentOpen = false">取消</Button>
          <Button @click="agreeSummaryConsent">同意並繼續</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>

    <Dialog :open="confirming" @update:open="(open) => { if (!open) confirming = false; }">
      <DialogContent>
        <DialogHeader>
          <DialogTitle>上傳錄音到 {{ cloudAsr.provider?.name }}？</DialogTitle>
          <DialogDescription>{{ uploadNotice }}</DialogDescription>
        </DialogHeader>
        <ul class="list-disc space-y-1 pl-5 text-sm text-muted-foreground">
          <li>錄音會壓縮後上傳，由服務辨識並依音訊長度向你的帳戶收費。</li>
          <li>完成後，程式會要求服務刪除這份音檔與結果。</li>
          <li v-if="cloudAsr.status?.keyterms">字典中的關鍵詞會一起送出，以提高專有名詞的正確率。</li>
          <li v-if="cloudAsr.status?.confirm !== 'always'">之後只會顯示提示，不再詢問；可在系統設定改成每次都確認。</li>
        </ul>
        <DialogFooter>
          <Button variant="outline" @click="confirming = false">取消</Button>
          <Button @click="confirmUpload">上傳並開始辨識</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>
</template>
