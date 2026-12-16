<script setup lang="ts">
// "AI 處理方式" (Settings page, docs/CLOUD_DEFAULT_PLAN.md 4.1): where new
// transcriptions run, the cloud provider's key, and when to confirm uploads.
import { onMounted, ref } from "vue";
import { toast } from "vue-sonner";
import { RouterLink } from "vue-router";
import AutoUploadConsentDialog from "@/components/settings/AutoUploadConsentDialog.vue";
import CloudAsrProviderPanel from "@/components/settings/CloudAsrProviderPanel.vue";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { IpcError } from "@/lib/ipc";
import { useCloudAsrStore } from "@/stores/cloudAsr";
import { useSystemStore } from "@/stores/system";
import { cn } from "@/lib/utils";

const cloud = useCloudAsrStore();
const system = useSystemStore();
const busy = ref(false);

onMounted(() => void cloud.refresh().catch(() => {}));

async function run(action: () => Promise<void>, done: string) {
  busy.value = true;
  try {
    await action();
    toast.success(done);
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "設定沒有儲存");
  } finally {
    busy.value = false;
  }
}

/** Switching to cloud while auto-transcribe is on first asks whether recordings may upload on their own. */
const autoConsentOpen = ref(false);

function setMode(on: boolean) {
  if (on === cloud.cloudMode) return;
  if (on && cloud.status?.autoTranscribe && !cloud.status.autoConsent) {
    autoConsentOpen.value = true;
    return;
  }
  void run(() => cloud.setCloud(on), on ? "新的辨識會使用雲端服務" : "新的辨識會在這台電腦執行");
}

async function switchToCloud(agree: boolean) {
  await run(async () => {
    if (agree) await cloud.giveAutoConsent();
    await cloud.setCloud(true);
  }, agree ? "新的辨識會使用雲端服務，錄完會自動上傳" : "新的辨識會使用雲端服務，錄完會等你開始辨識");
  autoConsentOpen.value = false;
}

function setConfirm(event: Event) {
  const value = (event.target as HTMLSelectElement).value === "always" ? "always" : "first";
  void run(() => cloud.setConfirm(value), "已更新上傳確認方式");
}

const MODES = [
  { cloud: true, title: "雲端（推薦）", text: "錄音上傳到語音辨識服務處理，不需要下載 AI 引擎與模型。依音訊長度向你的服務帳戶收費。" },
  { cloud: false, title: "本機", text: "錄音不離開這台電腦，免費。需要下載 AI 引擎（約 8 GB）與模型（2–5 GB），速度取決於顯示卡。" },
];
</script>

<template>
<Card class="gap-3 py-4">
  <CardHeader class="px-4">
    <CardTitle class="text-sm">AI 處理方式</CardTitle>
    <CardDescription>只影響之後開始的辨識；已完成的會議不變。新增會議時也可以只針對那一場改用另一種方式。</CardDescription>
  </CardHeader>
  <CardContent v-if="cloud.status" class="flex flex-col gap-3 px-4 text-sm">
    <div role="radiogroup" aria-label="AI 處理方式" class="grid gap-2 sm:grid-cols-2">
      <button
        v-for="m in MODES"
        :key="m.title"
        type="button"
        role="radio"
        :aria-checked="cloud.cloudMode === m.cloud"
        :disabled="busy"
        :class="cn(
          'flex flex-col gap-1 rounded-md border p-3 text-left transition-colors disabled:opacity-60',
          cloud.cloudMode === m.cloud ? 'border-primary bg-primary/5' : 'border-border hover:bg-accent/50',
        )"
        @click="setMode(m.cloud)"
      >
        <span class="font-medium">{{ m.title }}</span>
        <span class="text-xs text-muted-foreground">{{ m.text }}</span>
      </button>
    </div>

    <template v-if="cloud.cloudMode">
      <CloudAsrProviderPanel />
      <p v-if="!cloud.configured" class="text-xs text-warning" role="status">還沒有金鑰，新的辨識會無法開始。</p>
      <label class="flex flex-wrap items-center justify-between gap-2">
        <span>
          上傳前確認
          <span class="block text-xs text-muted-foreground">開始辨識前都會顯示上傳到哪裡與預估金額。</span>
        </span>
        <select
          :value="cloud.status.confirm"
          :disabled="busy"
          class="h-9 rounded-md border border-input bg-background px-2"
          @change="setConfirm"
        >
          <option value="first">只有第一次要確認</option>
          <option value="always">每次都要確認</option>
        </select>
      </label>
      <p class="text-xs text-muted-foreground">
        處理完成後，程式會要求服務刪除這份音檔與結果。單段重新辨識也會上傳那一段；雲端辨識的會議改講者人數時會整場重新辨識，都會另外計費。
      </p>
    </template>
    <p v-else-if="system.engine?.state === 'notInstalled'" class="text-xs text-warning" role="status">
      還沒安裝 AI 引擎。請到
      <RouterLink :to="{ name: 'models' }" class="underline underline-offset-2">模型管理</RouterLink>
      安裝引擎並下載模型。
    </p>
  </CardContent>
  <CardContent v-else class="px-4 text-sm text-muted-foreground">需在桌面應用程式中執行才能設定。</CardContent>
  <AutoUploadConsentDialog
    v-model:open="autoConsentOpen"
    :busy="busy"
    @agree="switchToCloud(true)"
    @decline="switchToCloud(false)"
  />
</Card>
</template>
