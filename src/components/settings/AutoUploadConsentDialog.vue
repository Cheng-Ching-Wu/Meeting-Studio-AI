<script setup lang="ts">
// Consent for uploading recordings without a per-recording confirmation:
// asked when auto-transcribe meets cloud mode (docs/CLOUD_DEFAULT_PLAN.md §10).
import { computed } from "vue";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { formatUsd, useCloudAsrStore } from "@/stores/cloudAsr";

defineProps<{ busy?: boolean }>();
const open = defineModel<boolean>("open", { required: true });
const emit = defineEmits<{ agree: []; decline: [] }>();

const cloud = useCloudAsrStore();
const perHour = computed(() => {
  const usd = cloud.estimate(3_600_000, cloud.status?.recordingLanguage);
  return usd === null ? null : formatUsd(usd);
});
</script>

<template>
<Dialog v-model:open="open">
  <DialogContent class="max-w-md">
    <DialogHeader>
      <DialogTitle>錄完自動上傳？</DialogTitle>
      <DialogDescription>
        自動辨識在雲端模式下，之後每次錄音整理完成都會直接上傳到
        {{ cloud.provider?.name ?? "雲端服務" }} 辨識，不再逐次確認。<template v-if="perHour">每小時音訊約 {{ perHour }}。</template>
      </DialogDescription>
    </DialogHeader>
    <p class="text-sm text-muted-foreground">不同意的話，錄完會先停在會議頁，按「開始辨識」才上傳。</p>
    <DialogFooter>
      <Button variant="outline" :disabled="busy" @click="emit('decline')">先不要</Button>
      <Button :disabled="busy" @click="emit('agree')">同意自動上傳</Button>
    </DialogFooter>
  </DialogContent>
</Dialog>
</template>
