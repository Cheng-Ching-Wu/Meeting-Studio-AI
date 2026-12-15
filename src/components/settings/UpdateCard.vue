<script setup lang="ts">
// Version, update check and installation (Settings page).
import { computed } from "vue";
import { Download, RefreshCw } from "@lucide/vue";
import { toast } from "vue-sonner";
import { Button } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Progress } from "@/components/ui/progress";
import { Switch } from "@/components/ui/switch";
import { IpcError } from "@/lib/ipc";
import { formatBytes } from "@/lib/format";
import { useUpdatesStore } from "@/stores/updates";

defineProps<{ currentVersion: string | null }>();

const updates = useUpdatesStore();
const s = computed(() => updates.status);
const busy = computed(() => ["checking", "downloading", "installing"].includes(s.value.state));
const progress = computed(() => {
  const v = s.value;
  if (v.state !== "downloading") return null;
  return {
    pct: v.total ? Math.min(100, (v.received / v.total) * 100) : null,
    text: v.total ? `${formatBytes(v.received)} / ${formatBytes(v.total)}` : formatBytes(v.received),
  };
});

async function toggle(on: boolean) {
  try {
    await updates.setAutoCheck(on);
  } catch (e) {
    toast.error(e instanceof IpcError ? e.message : "設定沒有儲存");
  }
}
</script>

<template>
<Card class="gap-3 py-4">
  <CardHeader class="px-4">
    <CardTitle class="text-sm">更新</CardTitle>
    <CardDescription>目前版本 {{ currentVersion ?? "—" }}。新版本從本專案的 GitHub 發布頁下載，安裝前會驗證簽章。</CardDescription>
    <CardAction>
      <Button variant="outline" size="sm" :disabled="busy" @click="updates.checkNow()">
        <RefreshCw class="size-4" :class="s.state === 'checking' && 'animate-spin'" />{{ s.state === "checking" ? "檢查中…" : "檢查更新" }}
      </Button>
    </CardAction>
  </CardHeader>
  <CardContent class="flex flex-col gap-3 px-4 text-sm">
    <div class="flex items-center justify-between gap-4">
      <div>
        <label for="auto-update-check">啟動時自動檢查更新</label>
        <p class="text-xs text-muted-foreground">只連到 github.com 查詢最新版本號，不傳送任何會議資料。</p>
      </div>
      <Switch id="auto-update-check" :model-value="updates.autoCheck" @update:model-value="toggle" />
    </div>

    <p v-if="s.state === 'upToDate'" class="text-muted-foreground" role="status">已是最新版本。</p>
    <p v-else-if="s.state === 'failed'" class="text-destructive" role="alert">{{ s.message }}</p>

    <div v-else-if="s.state === 'available'" class="flex flex-col gap-2 rounded-md border border-border p-3">
      <p class="font-medium">有新版本 {{ s.version }}</p>
      <p v-if="s.notes" class="max-h-40 overflow-auto whitespace-pre-wrap text-muted-foreground selectable">{{ s.notes }}</p>
      <p class="text-xs text-muted-foreground">安裝時程式會關閉並在完成後重新開啟；會議、模型與 AI 引擎都會保留。</p>
      <p v-if="updates.blockedBy" class="text-warning" role="status">{{ updates.blockedBy }}</p>
      <Button size="sm" class="self-start" :disabled="!!updates.blockedBy" @click="updates.install()">
        <Download class="size-4" />下載並安裝
      </Button>
    </div>

    <div v-else-if="s.state === 'downloading' && progress" class="flex flex-col gap-1.5">
      <div class="flex items-center justify-between text-xs text-muted-foreground">
        <span>下載 {{ s.version }}…</span><span>{{ progress.text }}</span>
      </div>
      <Progress :model-value="progress.pct ?? 0" class="h-1.5" aria-label="更新下載進度" />
    </div>
    <p v-else-if="s.state === 'installing'" class="text-muted-foreground" role="status">正在安裝 {{ s.version }}，程式即將關閉…</p>
  </CardContent>
</Card>
</template>
