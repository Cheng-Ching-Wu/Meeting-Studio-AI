<script setup lang="ts">
// Cloud transcription (Settings page): turn it on, store the provider's key.
// A preview until the first-run flow offers it (plan phase 2).
import { computed, onMounted, ref } from "vue";
import { toast } from "vue-sonner";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { IpcError, ipc } from "@/lib/ipc";
import { useCloudAsrStore } from "@/stores/cloudAsr";

const cloud = useCloudAsrStore();
const provider = computed(() => cloud.provider);
const key = ref("");
const busy = ref(false);

onMounted(() => void cloud.refresh().catch(() => {}));

async function run(action: () => Promise<void>, done: string, failed: string) {
  busy.value = true;
  try {
    await action();
    toast.success(done);
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : failed);
  } finally {
    busy.value = false;
  }
}

function toggle(on: boolean) {
  void run(() => cloud.setCloud(on), on ? "新的辨識會使用雲端服務" : "新的辨識會在這台電腦執行", "設定沒有儲存");
}

function saveKey() {
  const p = provider.value;
  if (!p || !key.value.trim()) return;
  void run(
    async () => {
      await cloud.setKey(p.id, key.value);
      key.value = "";
    },
    "金鑰已驗證並儲存",
    "金鑰沒有儲存",
  );
}

function test() {
  const p = provider.value;
  if (p) void run(() => ipc.cloudAsrTest(p.id), "連線正常", "連線測試失敗");
}

function removeKey() {
  const p = provider.value;
  if (p) void run(() => cloud.deleteKey(p.id), "金鑰已刪除", "金鑰沒有刪除");
}
</script>

<template>
<Card class="gap-3 py-4">
  <CardHeader class="px-4">
    <CardTitle class="text-sm">雲端語音辨識（預覽）</CardTitle>
    <CardDescription>
      開啟後，新的辨識會把錄音上傳到所選的服務處理，不需要在這台電腦安裝 AI 引擎與模型。服務依音訊長度向你的帳戶收費；處理完成後，程式會要求服務刪除這份音檔與結果。
    </CardDescription>
  </CardHeader>
  <CardContent v-if="cloud.status && provider" class="flex flex-col gap-3 px-4 text-sm">
    <div class="flex items-center justify-between gap-4">
      <div>
        <label for="cloud-asr-mode">使用雲端語音辨識</label>
        <p class="text-xs text-muted-foreground">
          只影響之後開始的辨識；已完成的會議不變。單段重新辨識與重新分離講者仍需要本機的 AI 引擎。
        </p>
      </div>
      <Switch
        id="cloud-asr-mode"
        :model-value="cloud.status.cloud"
        :disabled="busy || (!cloud.status.cloud && !provider.hasKey)"
        @update:model-value="toggle"
      />
    </div>
    <p v-if="!provider.hasKey" class="text-xs text-muted-foreground">先輸入 {{ provider.name }} 的 API 金鑰，才能開啟。</p>

    <div class="flex flex-col gap-2 rounded-md border border-border p-3">
      <p class="font-medium">{{ provider.name }}</p>
      <p class="text-xs text-muted-foreground">
        支援講者分離與逐字時間，含台灣華語。到 assemblyai.com 註冊後，在 Dashboard 的 API Keys 建立金鑰。金鑰只存在 Windows 認證管理員。
      </p>
      <p v-if="provider.hasKey" class="text-success" role="status">已設定金鑰</p>
      <form class="flex gap-2" @submit.prevent="saveKey">
        <Input
          v-model="key"
          type="password"
          autocomplete="off"
          :placeholder="provider.hasKey ? '輸入新金鑰以取代' : 'API 金鑰'"
          :aria-label="`${provider.name} API 金鑰`"
          :disabled="busy"
        />
        <Button type="submit" size="sm" :disabled="busy || !key.trim()">驗證並儲存</Button>
      </form>
      <div v-if="provider.hasKey" class="flex gap-2">
        <Button variant="outline" size="sm" :disabled="busy" @click="test">測試連線</Button>
        <Button variant="outline" size="sm" :disabled="busy" @click="removeKey">刪除金鑰</Button>
      </div>
    </div>
  </CardContent>
  <CardContent v-else class="px-4 text-sm text-muted-foreground">需在桌面應用程式中執行才能設定。</CardContent>
</Card>
</template>
