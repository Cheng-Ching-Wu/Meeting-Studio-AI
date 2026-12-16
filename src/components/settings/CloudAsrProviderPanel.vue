<script setup lang="ts">
// The selected cloud transcription provider: what it offers and costs, and
// its API key. Used in first-run setup and on the Settings page.
import { computed, ref } from "vue";
import { toast } from "vue-sonner";
import ExternalLink from "@/components/patterns/ExternalLink.vue";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { IpcError, ipc } from "@/lib/ipc";
import { estimateUsd, formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";

const cloud = useCloudAsrStore();
const provider = computed(() => cloud.provider);
const key = ref("");
const busy = ref(false);
const hourly = computed(() => (provider.value ? estimateUsd(provider.value, 3_600_000, false) : null));

// Where each provider issues keys.
const KEY_PAGES: Record<string, string> = { assemblyai: "https://www.assemblyai.com/dashboard/api-keys" };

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
  <div v-if="provider" class="flex flex-col gap-2 rounded-md border border-border p-3 text-sm">
    <div class="flex flex-wrap items-baseline justify-between gap-2">
      <p class="font-medium">{{ provider.name }}<span class="ml-2 text-xs font-normal text-muted-foreground">推薦</span></p>
      <p v-if="hourly !== null" class="text-xs text-muted-foreground">
        每小時音訊約 {{ formatUsd(hourly) }}（含講者分離；預估，以服務商帳單為準，價格資料 {{ provider.price.asOf }}）
      </p>
    </div>
    <p class="text-xs text-muted-foreground">
      支援講者分離與逐字時間，含台灣華語。註冊後在 Dashboard 的 API Keys 建立金鑰：
      <ExternalLink :href="KEY_PAGES[provider.id] ?? provider.price.source">取得金鑰</ExternalLink>。
      金鑰只存在 Windows 認證管理員，字典的關鍵詞會一起送出（每小時另加約 ${{ provider.price.keytermsPerHour.toFixed(2) }}）。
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
</template>
