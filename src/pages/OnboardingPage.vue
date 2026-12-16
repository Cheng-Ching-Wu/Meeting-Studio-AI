<script setup lang="ts">
// First-run setup (F-02). Every step shows the real state of this machine and
// can be skipped; skipping only means the features listed stay unavailable
// until the matching item is set up (Models / Settings pages).
import { computed, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  Check,
  Cloud,
  CheckCircle2,
  Cpu,
  FolderOpen,
  HardDrive,
  Laptop,
  MemoryStick,
  MonitorCog,
  RefreshCw,
  ShieldCheck,
  XCircle,
} from "@lucide/vue";
import AppLogo from "@/components/patterns/AppLogo.vue";
import ExternalLink from "@/components/patterns/ExternalLink.vue";
import EngineCard from "@/components/models/EngineCard.vue";
import HfTokenCard from "@/components/models/HfTokenCard.vue";
import ModelItem from "@/components/models/ModelItem.vue";
import EnvironmentTest from "@/components/onboarding/EnvironmentTest.vue";
import DataLocationPanel from "@/components/settings/DataLocationPanel.vue";
import ChatGptSettings from "@/components/settings/ChatGptSettings.vue";
import CloudAsrProviderPanel from "@/components/settings/CloudAsrProviderPanel.vue";
import CloudSummaryModels from "@/components/settings/CloudSummaryModels.vue";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { formatBytes, orUnknown } from "@/lib/format";
import { ALL_STEPS, computeNote, features, RESUME_KEY, stepsFor, unavailableAt, type Mode, type StepId } from "@/lib/onboarding";
import { estimateUsd, formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";
import { useModelsStore } from "@/stores/models";
import { useSettingsStore } from "@/stores/settings";
import { useSystemStore } from "@/stores/system";
import type { AppFolder, AppInfo } from "@/types/backend";
import { toast } from "vue-sonner";
import { cn } from "@/lib/utils";

const router = useRouter();
const system = useSystemStore();
const models = useModelsStore();
const settings = useSettingsStore();
const cloud = useCloudAsrStore();

// Which route the setup takes; new installs start on the cloud route.
const mode = ref<Mode>("cloud");
const consent = ref(false);
const steps = computed(() => stepsFor(mode.value));
const index = ref(0);
const step = computed<StepId>(() => steps.value[index.value]!.id);
const last = computed(() => index.value === steps.value.length - 1);
const cloudHourly = computed(() => {
  const usd = cloud.provider ? estimateUsd(cloud.provider, 3_600_000, false) : null;
  return usd === null ? null : formatUsd(usd);
});

// A cloud summary model with a key, or a signed-in ChatGPT plan.
const cloudSummary = ref(false);
async function loadSummaryState() {
  if (!inTauri()) return;
  const [cloudModels, accounts] = await Promise.all([
    ipc.cloudModelsList().catch(() => []),
    ipc.chatgptAccounts().catch(() => []),
  ]);
  cloudSummary.value = cloudModels.some((m) => m.hasKey) || accounts.some((a) => a.active);
}
watch(step, (id) => {
  if (id === "summary" || id === "test") void loadSummaryState();
});

const saving = ref(false);
/** Next step; leaving the mode step saves the choice. */
async function next() {
  if (step.value === "mode") {
    if (mode.value === "cloud" && !consent.value) return;
    saving.value = true;
    try {
      await cloud.setCloud(mode.value === "cloud");
    } catch (e) {
      toast.error(e instanceof IpcError ? e.message : "無法儲存設定");
      return;
    } finally {
      saving.value = false;
    }
  }
  index.value++;
}

const setup = computed(() => ({
  mode: mode.value,
  cloudKey: cloud.configured,
  cloudSummary: cloudSummary.value,
  engineReady: system.engine?.state === "ready",
  verdict: system.verdict.kind,
  ffmpegReady: system.ffmpeg?.state === "ready",
  ollamaRunning: system.ollama?.state === "running",
  tokenConfigured: models.tokenConfigured === true,
  models: models.models,
}));
const allFeatures = computed(() => features(setup.value));
const unavailable = computed(() => unavailableAt(step.value, allFeatures.value));

/** Steps with nothing left to do show a check in the step list. */
function stepDone(id: StepId, i: number): boolean {
  switch (id) {
    case "hardware":
      return !!system.hardware;
    case "cloud":
      return cloud.configured;
    case "summary":
      return cloudSummary.value;
    case "engine":
      return setup.value.engineReady && system.verdict.kind !== "none";
    case "ffmpeg":
      return setup.value.ffmpegReady;
    case "ollama":
      return setup.value.ollamaRunning;
    case "token":
      return setup.value.tokenConfigured;
    case "models":
      return unavailableAt("models", allFeatures.value).length === 0;
    case "test":
      return allFeatures.value.every((f) => !f.missing.length);
    default:
      return index.value > i; // nothing to set up: done once read
  }
}

// Models step: one row per recommended model.
const recommended = computed(() => {
  const seen = new Set<string>();
  const out = [];
  for (const r of models.recommendations.values()) {
    const m = models.models.find((x) => x.id === r.id);
    if (m && !seen.has(m.id)) {
      seen.add(m.id);
      out.push({ model: m, recommendation: r });
    }
  }
  return out;
});

const info = ref<AppInfo | null>(null);
async function openFolder(which: AppFolder) {
  try {
    await ipc.openFolder(which);
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "無法開啟資料夾");
  }
}

const ffmpegSource: Record<string, string> = {
  override: "環境變數指定",
  bundled: "隨應用程式安裝",
  development: "開發環境",
  systemPath: "系統 PATH",
};

const finishing = ref(false);
function finish() {
  return completeSetup(false);
}

async function completeSetup(openChatGpt: boolean) {
  finishing.value = true;
  try {
    // The route taken is the mode, even when the mode step was skipped via the step list.
    if (inTauri()) await cloud.setCloud(mode.value === "cloud");
    await settings.setOnboardingCompleted(true);
    await router.replace(openChatGpt ? { name: "models", hash: "#chatgpt-plan" } : { name: "overview" });
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "無法儲存設定");
  } finally {
    finishing.value = false;
  }
}

onMounted(async () => {
  await cloud.refresh().catch(() => {});
  if (cloud.status) mode.value = cloud.cloudMode ? "cloud" : "local";
  consent.value = mode.value === "cloud" && cloud.configured;
  // Back after the restart that finished a move (a step of the local route).
  const resumeId = localStorage.getItem(RESUME_KEY);
  localStorage.removeItem(RESUME_KEY);
  if (resumeId && !stepsFor(mode.value).some((s) => s.id === resumeId) && ALL_STEPS.some((s) => s.id === resumeId)) {
    mode.value = mode.value === "cloud" ? "local" : "cloud";
  }
  const resume = steps.value.findIndex((s) => s.id === resumeId);
  if (resume >= 0) index.value = resume;
  void loadSummaryState();
  if (inTauri()) info.value = await ipc.appInfo().catch(() => null);
  if (!system.ffmpeg) system.refreshFfmpeg();
});
</script>

<template>
  <div class="flex h-full">
    <!-- Steps -->
    <aside class="flex w-60 shrink-0 flex-col border-r border-border bg-sidebar px-4 py-5">
      <div class="mb-6 flex items-center gap-2 px-2">
        <AppLogo class="size-6 shrink-0" />
        <span class="text-sm font-semibold tracking-tight">首次設定</span>
      </div>
      <nav aria-label="設定步驟">
        <ol class="flex flex-col gap-0.5">
          <li v-for="(s, i) in steps" :key="s.id">
            <button
              type="button"
              :aria-current="i === index ? 'step' : undefined"
              :class="cn(
                'flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-sm transition-colors',
                i === index ? 'bg-accent text-accent-foreground' : 'text-muted-foreground hover:text-foreground',
              )"
              @click="index = i"
            >
              <span
                :class="cn(
                  'flex size-5 shrink-0 items-center justify-center rounded-full border text-[11px]',
                  stepDone(s.id, i) ? 'border-success bg-success/15 text-success' : 'border-border',
                )"
              >
                <Check v-if="stepDone(s.id, i)" class="size-3" /><template v-else>{{ i + 1 }}</template>
              </span>
              {{ s.title }}
            </button>
          </li>
        </ol>
      </nav>
      <Button variant="ghost" size="sm" class="mt-auto justify-start text-muted-foreground" :disabled="finishing" @click="finish">
        稍後再設定
      </Button>
    </aside>

    <!-- Content -->
    <div class="flex min-w-0 flex-1 flex-col">
      <main class="min-h-0 flex-1 overflow-auto">
        <div class="mx-auto flex max-w-3xl flex-col gap-5 px-8 py-8">
          <header>
            <p class="text-xs text-muted-foreground">步驟 {{ index + 1 }} / {{ steps.length }}</p>
            <h1 class="mt-1 text-xl font-semibold tracking-tight">{{ steps[index]!.title }}</h1>
          </header>

          <!-- 1 Welcome -->
          <template v-if="step === 'welcome'">
            <p class="text-sm leading-relaxed">
              Meeting Studio AI 把會議錄音轉成逐字稿、標出講者並產生摘要。下一步選擇處理方式：用雲端服務（推薦，不必下載 AI 模型），或完全在這台電腦執行。每個步驟都可以略過，之後也能在「系統設定」與「模型管理」完成。
            </p>
            <Card class="gap-2 py-4">
              <CardHeader class="px-4"><CardTitle class="flex items-center gap-2 text-sm"><ShieldCheck class="size-4" />隱私</CardTitle></CardHeader>
              <CardContent class="px-4 text-sm text-muted-foreground">
                <ul class="list-disc space-y-1.5 pl-5">
                  <li>雲端模式：辨識時把該場錄音上傳到你選的語音辨識服務，完成後要求服務刪除。開始辨識前會顯示上傳到哪裡與預估金額。</li>
                  <li>本機模式：錄音、語音辨識與講者分離都留在這台電腦。</li>
                  <li>雲端摘要要你自己設定服務；手動產生摘要前會確認服務與送出內容。</li>
                  <li>檢查更新需要網路，可在設定關閉啟動時檢查更新。</li>
                  <li>不收集使用資料，沒有遙測；紀錄檔不包含逐字稿內容或任何憑證。</li>
                </ul>
              </CardContent>
            </Card>
          </template>

          <!-- Mode -->
          <template v-else-if="step === 'mode'">
            <div role="radiogroup" aria-label="處理方式" class="grid gap-3 sm:grid-cols-2">
              <button
                v-for="m in ([
                  { id: 'cloud', icon: Cloud, title: '雲端（推薦）', lines: ['不需要下載 AI 引擎與模型', '錄音會上傳到語音辨識服務處理', `依音訊長度收費，每小時約 ${cloudHourly ?? '$0.23'}`, '需要網路與服務的 API 金鑰'] },
                  { id: 'local', icon: Laptop, title: '本機', lines: ['錄音不離開這台電腦，免費', '需要下載約 8 GB 的 AI 引擎與 2–5 GB 模型', '有 NVIDIA 顯示卡時較快', '摘要需另外安裝 Ollama'] },
                ] as const)"
                :key="m.id"
                type="button"
                role="radio"
                :aria-checked="mode === m.id"
                :class="cn(
                  'flex flex-col gap-2 rounded-lg border p-4 text-left transition-colors',
                  mode === m.id ? 'border-primary bg-primary/5' : 'border-border hover:bg-accent/50',
                )"
                @click="mode = m.id"
              >
                <span class="flex items-center gap-2 font-medium"><component :is="m.icon" class="size-4" />{{ m.title }}</span>
                <ul class="list-disc space-y-0.5 pl-5 text-xs text-muted-foreground">
                  <li v-for="line in m.lines" :key="line">{{ line }}</li>
                </ul>
              </button>
            </div>
            <label v-if="mode === 'cloud'" class="flex items-start gap-2 rounded-md border border-border p-3 text-sm">
              <input v-model="consent" type="checkbox" class="mt-0.5 size-4" />
              <span>
                我了解辨識時錄音檔會上傳到 {{ cloud.provider?.name ?? "AssemblyAI" }} 處理，並依音訊長度向我的帳戶收費
                （每小時約 {{ cloudHourly ?? "$0.23" }}，預估，以服務商帳單為準）。
              </span>
            </label>
            <p class="text-xs text-muted-foreground">兩種方式可以同時設定，之後在「系統設定 → AI 處理方式」隨時切換。</p>
          </template>

          <!-- Cloud provider -->
          <template v-else-if="step === 'cloud'">
            <p class="text-sm text-muted-foreground">
              選擇語音辨識服務並填入 API 金鑰。儲存前會先向服務驗證金鑰。之後會加入更多服務商。
            </p>
            <CloudAsrProviderPanel />
          </template>

          <!-- Summary -->
          <template v-else-if="step === 'summary'">
            <p class="text-sm text-muted-foreground">
              摘要可以用雲端 AI 服務的 API 金鑰，或符合資格的 ChatGPT Plus／Pro 方案。不需要的話可以略過，之後在「模型管理 → 雲端服務」設定。
            </p>
            <CloudSummaryModels @changed="loadSummaryState" />
            <ChatGptSettings />
          </template>

          <!-- 2 Hardware -->
          <template v-else-if="step === 'hardware'">
            <div class="flex items-center justify-between gap-3">
              <p class="text-sm text-muted-foreground">實際偵測到的硬體。能否使用 GPU 以下一步的實測為準，不依名稱判斷。</p>
              <Button variant="outline" size="sm" :disabled="system.detecting" @click="system.detectHardware()">
                <RefreshCw class="size-4" :class="system.detecting && 'animate-spin'" />重新偵測
              </Button>
            </div>
            <p v-if="system.hardwareError" class="text-sm text-destructive" role="alert">{{ system.hardwareError }}</p>
            <ul v-if="system.hardware" class="divide-y divide-border rounded-md border border-border text-sm">
              <li class="flex items-center gap-3 px-3 py-2.5">
                <Cpu class="size-4 text-muted-foreground" /><span class="w-20 text-muted-foreground">CPU</span>
                <span class="selectable">{{ orUnknown(system.hardware.cpu?.name) }}</span>
              </li>
              <li class="flex items-center gap-3 px-3 py-2.5">
                <MemoryStick class="size-4 text-muted-foreground" /><span class="w-20 text-muted-foreground">記憶體</span>
                <span>{{ formatBytes(system.hardware.memory?.totalBytes) }}（可用 {{ formatBytes(system.hardware.memory?.availableBytes) }}）</span>
              </li>
              <li v-for="g in system.hardware.gpus" :key="g.luid" class="flex items-center gap-3 px-3 py-2.5">
                <MonitorCog class="size-4 text-muted-foreground" /><span class="w-20 text-muted-foreground">顯示卡</span>
                <span class="selectable">{{ g.name }}</span>
                <span class="text-muted-foreground">專用記憶體 {{ formatBytes(g.dedicatedVideoMemory) }}</span>
              </li>
              <li v-if="!system.hardware.gpus.length" class="flex items-center gap-3 px-3 py-2.5">
                <MonitorCog class="size-4 text-muted-foreground" /><span class="w-20 text-muted-foreground">顯示卡</span>
                <span class="text-muted-foreground">未偵測到</span>
              </li>
              <li v-for="d in system.hardware.disks" :key="d.root" class="flex items-center gap-3 px-3 py-2.5">
                <HardDrive class="size-4 text-muted-foreground" /><span class="w-20 text-muted-foreground">磁碟 {{ d.root }}</span>
                <span>可用 {{ formatBytes(d.freeBytes) }} / {{ formatBytes(d.totalBytes) }}</span>
              </li>
            </ul>
            <p v-else-if="system.detecting" class="text-sm text-muted-foreground">偵測中…</p>
            <p v-if="system.hardware?.errors.length" class="flex items-start gap-2 text-xs text-warning">
              <AlertTriangle class="mt-0.5 size-3.5 shrink-0" /><span>部分資訊無法偵測：{{ system.hardware.errors.join("；") }}</span>
            </p>
          </template>

          <!-- 3 Engine -->
          <template v-else-if="step === 'engine'">
            <p class="text-sm text-muted-foreground">
              AI 引擎負責語音辨識、講者分離與字詞對齊。啟動後請執行一次相容性測試：它會在每個裝置上實際運算，決定這台電腦用 GPU 還是 CPU，並作為模型推薦的依據。
            </p>
            <EngineCard />
          </template>

          <!-- 4 FFmpeg -->
          <template v-else-if="step === 'ffmpeg'">
            <p class="text-sm text-muted-foreground">FFmpeg 用來讀取各種格式的音訊與影片檔（MP3、M4A、MP4 等），並轉成 AI 處理用的格式。</p>
            <Card class="gap-2 py-4">
              <CardContent class="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 text-sm">
                <template v-if="!system.ffmpeg"><span class="text-muted-foreground">檢查中…</span></template>
                <template v-else-if="system.ffmpeg.state === 'ready'">
                  <CheckCircle2 class="size-4 text-success" />
                  <span class="font-medium">FFmpeg {{ system.ffmpeg.version }}</span>
                  <span class="text-muted-foreground">{{ ffmpegSource[system.ffmpeg.source] }}</span>
                  <span class="w-full pl-8 font-mono text-xs break-all text-muted-foreground selectable">{{ system.ffmpeg.dir }}</span>
                </template>
                <template v-else>
                  <XCircle class="size-4 text-destructive" />
                  <span class="text-destructive" role="alert">{{ system.ffmpeg.message }}</span>
                  <span v-if="system.ffmpeg.state === 'broken'" class="w-full pl-8 font-mono text-xs break-all text-muted-foreground">{{ system.ffmpeg.dir }}</span>
                </template>
                <Button variant="outline" size="sm" class="ml-auto" @click="system.refreshFfmpeg()"><RefreshCw class="size-4" />重新檢查</Button>
              </CardContent>
            </Card>
            <p v-if="system.ffmpeg && system.ffmpeg.state !== 'ready'" class="text-sm text-muted-foreground">
              FFmpeg 也可以放在系統 PATH 中的任何資料夾（需同時有 ffmpeg.exe 與 ffprobe.exe），放好後按「重新檢查」。
            </p>
          </template>

          <!-- 5 Ollama -->
          <template v-else-if="step === 'ollama'">
            <p class="text-sm text-muted-foreground">
              本機摘要由 Ollama 執行。Ollama 是免費的獨立程式，安裝後會在背景執行，本程式透過 127.0.0.1 連線。
            </p>
            <Card class="gap-2 py-4">
              <CardContent class="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 text-sm">
                <template v-if="!system.ollama"><span class="text-muted-foreground">檢查中…</span></template>
                <template v-else-if="system.ollama.state === 'running'">
                  <CheckCircle2 class="size-4 text-success" />
                  <span class="font-medium">Ollama {{ system.ollama.version }} 執行中</span>
                  <span class="text-muted-foreground">已安裝 {{ system.ollama.models.length }} 個模型</span>
                </template>
                <template v-else>
                  <XCircle class="size-4 text-destructive" />
                  <span class="text-destructive" role="alert">{{ system.ollama.message }}</span>
                </template>
                <Button variant="outline" size="sm" class="ml-auto" @click="system.refreshOllama()"><RefreshCw class="size-4" />重新檢查</Button>
              </CardContent>
            </Card>
            <p v-if="system.ollama?.state !== 'running'" class="flex flex-wrap items-center gap-1 text-sm text-muted-foreground">
              尚未安裝的話，請從 <ExternalLink href="https://ollama.com/download">ollama.com</ExternalLink> 下載安裝；已安裝的話請先開啟 Ollama，再按「重新檢查」。
            </p>
          </template>

          <!-- 6 Token -->
          <template v-else-if="step === 'token'">
            <p class="text-sm text-muted-foreground">
              只有講者分離模型需要 Hugging Face Token：模型作者要求先同意使用條款才能下載。不需要分辨講者的話可以略過。
            </p>
            <HfTokenCard />
          </template>

          <!-- 7 Models -->
          <template v-else-if="step === 'models'">
            <template v-if="system.verdict.kind === 'none'">
              <p class="text-sm text-warning">還沒有相容性測試結果，無法依這台電腦推薦模型。</p>
              <Button variant="outline" size="sm" class="self-start" @click="index = steps.findIndex((s) => s.id === 'engine')">
                <ArrowLeft class="size-4" />回到 AI 引擎步驟
              </Button>
            </template>
            <template v-else>
              <p class="text-sm text-muted-foreground">
                依這台電腦的實測結果與目前可用的記憶體推薦。下載在背景進行，可以先繼續下一步；也可以到「模型管理」選擇其他模型。
              </p>
              <p v-if="computeNote(system.verdict.kind)" class="text-sm text-warning">{{ computeNote(system.verdict.kind) }}</p>
              <Card class="gap-0 py-0">
                <ul class="divide-y divide-border">
                  <ModelItem v-for="r in recommended" :key="r.model.id" :model="r.model" :recommendation="r.recommendation" />
                </ul>
              </Card>
            </template>
          </template>

          <!-- 3 Storage -->
          <template v-else-if="step === 'storage'">
            <p class="text-sm text-muted-foreground">
              會議、錄音、AI 模型與 AI 引擎都存放在這個資料夾，AI 引擎約 8 GB，每個模型 0.4–3 GB。
              系統磁碟空間不夠時，建議在下載前先搬到其他磁碟。
            </p>
            <Card v-if="info" class="gap-2 py-4">
              <CardContent class="px-4 text-sm">
                <dl class="grid grid-cols-[6rem_1fr_auto] items-center gap-x-3 gap-y-2">
                  <template
                    v-for="f in ([
                      { key: 'data', label: '資料夾', path: info.dataDir },
                      { key: 'meetings', label: '會議與錄音', path: info.meetingsDir },
                      { key: 'models', label: 'AI 模型', path: info.modelsDir },
                      { key: 'logs', label: '紀錄檔', path: info.logsDir },
                    ] as const)"
                    :key="f.key"
                  >
                    <dt class="text-muted-foreground">{{ f.label }}</dt>
                    <dd class="font-mono text-xs break-all selectable">{{ f.path }}</dd>
                    <Button variant="ghost" size="sm" :aria-label="`開啟${f.label}資料夾`" @click="openFolder(f.key)">
                      <FolderOpen class="size-4" />開啟
                    </Button>
                  </template>
                </dl>
                <p class="mt-3 text-muted-foreground">所在磁碟可用空間 {{ formatBytes(info.dataFreeBytes) }}。</p>
              </CardContent>
            </Card>
            <DataLocationPanel v-if="info" resume-step="storage" />
          </template>

          <!-- 9 Test -->
          <template v-else-if="step === 'test'">
            <EnvironmentTest v-if="mode === 'local'" />
            <section aria-labelledby="summary-heading" class="flex flex-col gap-2">
              <h2 id="summary-heading" class="text-sm font-medium">目前可用的功能</h2>
              <div v-if="mode === 'local'" class="flex flex-wrap items-center gap-2">
                <p class="text-xs text-muted-foreground">符合資格的 Plus／Pro 方案可用於手動摘要。</p>
                <Button variant="outline" size="sm" :disabled="finishing" @click="completeSetup(true)">完成設定並前往 ChatGPT 方案</Button>
              </div>
              <ul class="divide-y divide-border rounded-md border border-border text-sm">
                <li v-for="f in allFeatures" :key="f.id" class="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2.5">
                  <CheckCircle2 v-if="!f.missing.length" class="size-4 text-success" />
                  <XCircle v-else class="size-4 text-muted-foreground" />
                  <span class="font-medium">{{ f.label }}</span>
                  <span v-if="f.missing.length" class="text-muted-foreground">{{ f.missing.map((m) => m.text).join("、") }}</span>
                  <span v-else class="text-success">可以使用</span>
                </li>
              </ul>
              <p v-if="computeNote(system.verdict.kind)" class="text-xs text-muted-foreground">{{ computeNote(system.verdict.kind) }}</p>
            </section>
          </template>

          <!-- What skipping this step costs -->
          <div v-if="unavailable.length && step !== 'test'" class="rounded-md border border-warning/40 bg-warning/5 px-4 py-3 text-sm" role="status">
            <p class="font-medium text-warning">略過這一步，以下功能暫時無法使用：</p>
            <ul class="mt-1.5 list-disc space-y-0.5 pl-5 text-muted-foreground">
              <li v-for="u in unavailable" :key="u.label">{{ u.label }}（{{ u.reasons.join("、") }}）</li>
            </ul>
          </div>
        </div>
      </main>

      <footer class="flex items-center gap-2 border-t border-border px-8 py-3">
        <Button variant="ghost" :disabled="index === 0" @click="index--"><ArrowLeft class="size-4" />上一步</Button>
        <div class="ml-auto flex gap-2">
          <!-- Skipping is allowed everywhere; the button says which it is. -->
          <Button v-if="!last && unavailable.length" variant="outline" @click="next">略過<ArrowRight class="size-4" /></Button>
          <Button
            v-else-if="!last"
            :disabled="saving || (step === 'mode' && mode === 'cloud' && !consent)"
            @click="next"
          >下一步<ArrowRight class="size-4" /></Button>
          <Button v-else :disabled="finishing" @click="finish">完成設定</Button>
        </div>
      </footer>
    </div>
  </div>
</template>
