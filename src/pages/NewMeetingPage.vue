<script setup lang="ts">
// Import audio files (F-03): each file becomes its own meeting and is
// queued for transcription. Files are read by the app (ffprobe), copied
// into the meeting folder, and never changed.
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { RouterLink, useRouter } from "vue-router";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { toast } from "vue-sonner";
import { AlertTriangle, FileAudio, Loader2, Upload, X } from "@lucide/vue";
import PageHeader from "@/components/patterns/PageHeader.vue";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { formatBytes, formatClock } from "@/lib/format";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import {
  AUDIO_EXTENSIONS,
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
import type { AudioInspection, MeetingLanguage, SummaryDetailLevel, SummaryTemplate } from "@/types/backend";

const router = useRouter();
const models = useModelsStore();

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
let nextKey = 1;

async function add(paths: string[]) {
  const fresh = paths.filter((p) => !files.value.some((f) => f.path === p));
  const unsupported = fresh.filter((p) => !hasAudioExtension(p));
  if (unsupported.length) {
    toast.error(`有 ${unsupported.length} 個檔案不是支援的音訊格式`, {
      description: `支援：${AUDIO_EXTENSIONS.map((e) => e.toUpperCase()).join("、")}`,
    });
  }
  for (const path of fresh.filter(hasAudioExtension)) {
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
const chosenSummary = computed(() =>
  models.summaryModels.some((model) => model.id === summaryModel.value) ? summaryModel.value : models.defaultSummaryId,
);

const asrModels = computed(() => models.models.filter((m) => m.kind === "asr" && (m.status === "ready" || m.status === "bundled")));
const asrModel = ref<string>("");
const chosenAsr = computed(() => asrModel.value || asrModels.value.find((m) => m.isDefault)?.id || asrModels.value[0]?.id || "");
const diarizationReady = computed(() =>
  models.models.some((m) => m.kind === "diarization" && (m.status === "ready" || m.status === "bundled")),
);

const speakerError = computed(() => speakerProblem(speakerMode.value, ...speakerFields()));
const ready = computed(() => files.value.filter((f) => f.state === "ready"));
const busy = ref(false);
const blocker = computed(() => {
  if (!asrModels.value.length) return "還沒有可用的語音辨識模型";
  if (speakerError.value) return speakerError.value;
  if (automaticSummary.value && !chosenSummary.value) return "自動摘要需要可用的本機 Ollama 模型";
  if (automaticSummary.value && !summaryTemplateId.value) return templateError.value ?? "正在讀取摘要範本";
  if (!ready.value.length) return files.value.length ? "等待檔案檢查完成" : "請先加入音訊檔";
  return null;
});

async function start() {
  if (blocker.value || busy.value) return;
  busy.value = true;
  const tags = parseTags(tagsText.value);
  const autoSummary = automaticSummary.value ? {
    modelId: chosenSummary.value, detailLevel: summaryDetail.value, templateId: summaryTemplateId.value || undefined,
  } : undefined;
  const created: string[] = [];
  for (const f of [...ready.value]) {
    f.state = "importing";
    try {
      const r = await ipc.meetingImport({
        path: f.path,
        title: f.title.trim() || null,
        meetingDate: f.date || null,
        tags,
        language: language.value,
        asrModel: chosenAsr.value || null,
        speakers: speakerHint(speakerMode.value, ...speakerFields()),
        channel: f.channel === "mix" ? null : Number(f.channel),
        device: device.value === "default" ? null : device.value,
        autoSummary,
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
    <PageHeader title="新增會議" description="匯入錄音檔，在本機辨識成繁體中文逐字稿。每個檔案建立一場會議，原始檔不會被修改。" />

    <div class="flex max-w-4xl flex-col gap-6 px-8 py-6">
      <p v-if="!asrModels.length && models.models.length" role="alert" class="flex items-start gap-2 text-sm text-warning">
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
          <Button variant="outline" size="sm" :disabled="!inTauri()" @click="pick">選擇檔案</Button>
        </div>

        <ul v-if="files.length" class="divide-y divide-border rounded-lg border border-border bg-card">
          <li v-for="f in files" :key="f.key" class="flex flex-col gap-3 px-4 py-4">
            <div class="flex items-start gap-3">
              <FileAudio class="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
              <div class="min-w-0 flex-1">
                <p class="selectable truncate text-sm font-medium">{{ f.fileName }}</p>
                <p v-if="f.state === 'inspecting'" class="flex items-center gap-1.5 text-xs text-muted-foreground" role="status">
                  <Loader2 class="size-3 animate-spin" aria-hidden="true" />檢查檔案中…
                </p>
                <p v-else-if="f.inspection" class="text-xs text-muted-foreground">{{ describe(f.inspection) }}</p>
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
              <Button variant="ghost" size="icon" class="size-7" :disabled="f.state === 'importing'" :aria-label="`移除 ${f.fileName}`" @click="remove(f)">
                <X class="size-3.5" aria-hidden="true" />
              </Button>
            </div>
            <div v-if="f.state === 'ready' || f.state === 'importing'" class="grid grid-cols-[1fr_10rem] gap-3 pl-7" :class="(f.inspection?.channels ?? 1) > 1 ? 'grid-cols-[1fr_10rem_10rem]' : ''">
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
            <p v-else-if="!diarizationReady && models.models.length" class="text-xs text-muted-foreground">
              講者分離模型尚未下載，逐字稿會只有一位講者。可到
              <RouterLink :to="{ name: 'models' }" class="underline underline-offset-2">模型管理</RouterLink>
              下載。
            </p>
          </div>
          <div class="flex flex-col gap-1.5">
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
            <p id="auto-summary-description" class="mt-1 text-xs text-muted-foreground">使用本機 Ollama，套用到這次匯入的所有音訊。</p>
          </div>
        </div>
        <div v-if="automaticSummary && models.summaryModels.length" class="grid grid-cols-1 gap-4 sm:grid-cols-3">
          <div class="flex flex-col gap-1.5">
            <Label for="auto-summary-model" class="text-xs">摘要模型</Label>
            <Select :model-value="chosenSummary" :disabled="busy" @update:model-value="summaryModel = String($event)">
              <SelectTrigger id="auto-summary-model" class="w-full"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem v-for="model in models.summaryModels" :key="model.id" :value="model.id">{{ model.name }}</SelectItem>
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
          <span>請啟動 Ollama，並在模型管理確認已安裝摘要模型。</span>
          <Button variant="outline" size="sm" :disabled="models.loading" @click="models.refresh()">重新檢查</Button>
        </div>
        <div v-if="automaticSummary && templateError" class="flex items-center gap-2">
          <p class="text-xs text-destructive" role="alert">{{ templateError }}</p>
          <Button variant="outline" size="sm" @click="loadTemplates">重新讀取範本</Button>
        </div>
      </section>

      <div class="flex items-center justify-end gap-3">
        <span v-if="blocker" class="text-xs text-muted-foreground">{{ blocker }}</span>
        <Button :disabled="!!blocker || busy" @click="start">
          <Loader2 v-if="busy" class="size-4 animate-spin" aria-hidden="true" />
          開始辨識{{ ready.length > 1 ? `（${ready.length} 個檔案）` : "" }}
        </Button>
      </div>
    </div>
  </div>
</template>
