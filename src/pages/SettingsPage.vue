<script setup lang="ts">
import { RouterLink } from "vue-router";
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { FolderOpen, ListChecks, Monitor, Moon, Sun } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import PageHeader from "@/components/patterns/PageHeader.vue";
import BackupCard from "@/components/settings/BackupCard.vue";
import AutoUploadConsentDialog from "@/components/settings/AutoUploadConsentDialog.vue";
import CloudAsrCard from "@/components/settings/CloudAsrCard.vue";
import DataLocationPanel from "@/components/settings/DataLocationPanel.vue";
import UpdateCard from "@/components/settings/UpdateCard.vue";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { useCloudAsrStore } from "@/stores/cloudAsr";
import { useSettingsStore } from "@/stores/settings";
import { inTauri, ipc, IpcError } from "@/lib/ipc";
import { toast } from "vue-sonner";
import type { AppInfo, ThemePreference } from "@/types/backend";
import { cn } from "@/lib/utils";

const settings = useSettingsStore();
const info = ref<AppInfo | null>(null);
const router = useRouter();

async function openData() {
  try {
    await ipc.openFolder("data");
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "無法開啟資料夾");
  }
}

const themes: { value: ThemePreference; label: string; icon: typeof Moon }[] = [
  { value: "dark", label: "深色", icon: Moon },
  { value: "light", label: "淺色", icon: Sun },
  { value: "system", label: "跟隨系統", icon: Monitor },
];

/** Ask about the participants' consent before each recording. */
const consentReminder = ref(true);
/** Queue recognition as soon as a recording is finalized (default: review first). */
const autoTranscribe = ref(false);

/** Automatic summaries may send transcripts to a cloud model without the per-summary confirmation. */
const summaryAutoConsent = ref(false);
/** Minimizing while something runs opens the mini window (default on). */
const miniOnMinimize = ref(true);

const SWITCHES = {
  "recording.consent_reminder": consentReminder,
  "recording.auto_transcribe": autoTranscribe,
  "cloud_summary.auto_consent": summaryAutoConsent,
  "window.mini_on_minimize": miniOnMinimize,
};

async function saveSwitch(key: keyof typeof SWITCHES, v: boolean) {
  const target = SWITCHES[key];
  target.value = v;
  try {
    await ipc.settingsSet(key, v);
  } catch (e) {
    target.value = !v;
    toast.error(e instanceof IpcError ? e.message : "設定沒有儲存");
  }
  if (key === "recording.auto_transcribe") await cloudAsr.refresh().catch(() => {});
}

const cloudAsr = useCloudAsrStore();
/** Turning on auto-transcribe in cloud mode first asks whether recordings may upload on their own. */
const autoConsentOpen = ref(false);
const autoConsentBusy = ref(false);

function setAutoTranscribe(v: boolean) {
  if (v && cloudAsr.cloudMode && !cloudAsr.status?.autoConsent) {
    autoConsentOpen.value = true;
    return;
  }
  void saveSwitch("recording.auto_transcribe", v);
}

async function answerAutoConsent(agree: boolean) {
  autoConsentBusy.value = true;
  try {
    if (agree) await cloudAsr.giveAutoConsent();
    await saveSwitch("recording.auto_transcribe", true);
    autoConsentOpen.value = false;
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "設定沒有儲存");
  } finally {
    autoConsentBusy.value = false;
  }
}

async function loadInfo() {
  info.value = await ipc.appInfo();
}

onMounted(async () => {
  if (!inTauri()) return;
  const [appInfo, all] = await Promise.all([ipc.appInfo(), ipc.settingsGetAll().catch(() => ({}) as Record<string, unknown>)]);
  info.value = appInfo;
  consentReminder.value = all["recording.consent_reminder"] !== false;
  autoTranscribe.value = all["recording.auto_transcribe"] === true;
  summaryAutoConsent.value = all["cloud_summary.auto_consent"] === true;
  miniOnMinimize.value = all["window.mini_on_minimize"] !== false;
});
</script>

<template>
  <div>
    <PageHeader title="系統設定" />
    <div class="flex max-w-3xl flex-col gap-4 px-8 py-6">
      <CloudAsrCard />

      <Card class="gap-3 py-4">
        <CardHeader class="px-4">
          <CardTitle class="text-sm">外觀</CardTitle>
        </CardHeader>
        <CardContent class="px-4">
          <div role="radiogroup" aria-label="主題" class="inline-flex gap-1 rounded-md border border-border p-1">
            <button
              v-for="th in themes"
              :key="th.value"
              type="button"
              role="radio"
              :aria-checked="settings.theme === th.value"
              :class="cn(
                'flex items-center gap-1.5 rounded px-3 py-1.5 text-sm transition-colors',
                settings.theme === th.value ? 'bg-accent text-accent-foreground' : 'text-muted-foreground hover:text-foreground',
              )"
              @click="settings.setTheme(th.value)"
            >
              <component :is="th.icon" class="size-4" />{{ th.label }}
            </button>
          </div>
          <div class="mt-4 flex items-center justify-between gap-4 text-sm">
            <div>
              <label for="mini-on-minimize">最小化時顯示精簡視窗</label>
              <p class="text-xs text-muted-foreground">錄音中或有背景作業時，把主視窗最小化會在右下角顯示置頂的精簡視窗。</p>
            </div>
            <Switch
              id="mini-on-minimize"
              :model-value="miniOnMinimize"
              @update:model-value="(v: boolean) => saveSwitch('window.mini_on_minimize', v)"
            />
          </div>
        </CardContent>
      </Card>

      <Card class="gap-3 py-4">
        <CardHeader class="px-4">
          <CardTitle class="text-sm">資料儲存</CardTitle>
          <CardDescription>所有會議、音訊、模型與 AI 引擎都儲存在這台電腦的同一個資料夾，雲端模式只在辨識時上傳該場錄音。</CardDescription>
          <CardAction v-if="info">
            <Button variant="outline" size="sm" @click="openData"><FolderOpen class="size-4" />開啟資料夾</Button>
          </CardAction>
        </CardHeader>
        <CardContent class="px-4 text-sm">
          <dl v-if="info" class="grid grid-cols-[8rem_minmax(0,1fr)] gap-y-1.5">
            <dt class="text-muted-foreground">資料目錄</dt><dd class="font-mono text-xs break-all selectable">{{ info.dataDir }}</dd>
            <dt class="text-muted-foreground">資料庫</dt><dd class="font-mono text-xs break-all selectable">{{ info.database }}</dd>
            <dt class="text-muted-foreground">版本</dt><dd>{{ info.version }}（資料庫結構 v{{ info.schemaVersion }}）</dd>
          </dl>
          <p v-else class="text-muted-foreground">需在桌面應用程式中執行才能顯示。</p>
          <div v-if="info" class="mt-3"><DataLocationPanel @changed="loadInfo" /></div>
        </CardContent>
      </Card>

      <BackupCard />

      <Card class="gap-3 py-4">
        <CardHeader class="px-4">
          <CardTitle class="text-sm">錄音</CardTitle>
          <CardDescription>錄音裝置在「會議錄音」頁選擇，會記住上次的選擇。</CardDescription>
        </CardHeader>
        <CardContent class="flex flex-col gap-3 px-4 text-sm">
          <div class="flex items-center justify-between gap-4">
            <label for="consent-reminder">開始錄音前提醒取得與會者同意</label>
            <Switch
              id="consent-reminder"
              :model-value="consentReminder"
              @update:model-value="(v: boolean) => saveSwitch('recording.consent_reminder', v)"
            />
          </div>
          <div class="flex items-center justify-between gap-4">
            <div>
              <label for="auto-transcribe">錄音整理完成後自動開始辨識</label>
              <p class="text-xs text-muted-foreground">關閉時會先開啟會議讓你確認錄音，再手動開始辨識。自動辨識使用中文與預設模型。</p>
            </div>
            <Switch
              id="auto-transcribe"
              :model-value="autoTranscribe"
              @update:model-value="setAutoTranscribe"
            />
          </div>
          <p v-if="cloudAsr.autoWaiting" class="-mt-1 text-xs text-warning" role="status">
            雲端模式下錄完不會自動上傳，會先停在會議頁等你按「開始辨識」。
            <button type="button" class="underline underline-offset-2" @click="autoConsentOpen = true">同意自動上傳</button>
          </p>
          <p v-else-if="cloudAsr.autoUpload" class="-mt-1 text-xs text-muted-foreground">
            雲端模式下錄完會直接上傳到 {{ cloudAsr.provider?.name }} 辨識。
          </p>
          <div class="flex items-center justify-between gap-4">
            <div>
              <label for="summary-auto-consent">自動摘要可直接送到雲端模型</label>
              <p class="text-xs text-muted-foreground">新增會議時選了雲端模型或 ChatGPT 做自動摘要，辨識完成後會直接送出逐字稿，不再逐次確認。關閉後，使用雲端模型的自動摘要會先詢問。</p>
            </div>
            <Switch
              id="summary-auto-consent"
              :model-value="summaryAutoConsent"
              @update:model-value="(v: boolean) => saveSwitch('cloud_summary.auto_consent', v)"
            />
          </div>
        </CardContent>
      </Card>

      <Card class="gap-3 py-4">
        <CardHeader class="px-4">
          <CardTitle class="text-sm">首次設定</CardTitle>
          <CardDescription>重新檢查 AI 引擎、FFmpeg、Ollama 與模型，並執行環境測試。</CardDescription>
          <CardAction>
            <Button variant="outline" size="sm" @click="router.push({ name: 'onboarding' })"><ListChecks class="size-4" />重新執行</Button>
          </CardAction>
        </CardHeader>
      </Card>

      <UpdateCard :current-version="info?.version ?? null" />

      <Card class="gap-3 py-4">
        <CardHeader class="px-4">
          <CardTitle class="text-sm">隱私</CardTitle>
        </CardHeader>
        <CardContent class="px-4 text-sm text-muted-foreground">
          <ul class="list-disc space-y-1 pl-5">
            <li>不收集使用資料，沒有遙測與雲端同步。</li>
            <li>自動摘要只使用本機 Ollama。手動摘要可選擇雲端模型，每次都須確認才會傳送逐字稿與範本。</li>
            <li>雲端模式：辨識時把該場錄音上傳到所選的語音辨識服務，完成後要求服務刪除；開始前會顯示預估金額。</li>
            <li>本機模式：音訊、語音辨識與講者分離都留在這台電腦。</li>
            <li>API 金鑰與 ChatGPT 權杖存於 Windows 認證管理員。</li>
            <li>在 <RouterLink :to="{ name: 'models', hash: '#chatgpt-plan' }" class="underline underline-offset-2">模型管理</RouterLink> 管理 ChatGPT 方案登入。</li>
            <li>紀錄檔不包含逐字稿內容或任何憑證。</li>
            <li>檢查更新只連到 github.com 查詢版本，可在上方「更新」關閉。</li>
          </ul>
        </CardContent>
      </Card>
    </div>
    <AutoUploadConsentDialog
      v-model:open="autoConsentOpen"
      :busy="autoConsentBusy"
      @agree="answerAutoConsent(true)"
      @decline="answerAutoConsent(false)"
    />
  </div>
</template>
