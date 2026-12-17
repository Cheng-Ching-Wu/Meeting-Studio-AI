<script setup lang="ts">
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import "vue-sonner/style.css";
import { listen } from "@tauri-apps/api/event";
import AppShell from "@/components/templates/AppShell.vue";
import MiniWindow from "@/components/mini/MiniWindow.vue";
import RecoveryScreen from "@/pages/RecoveryScreen.vue";
import { toast } from "vue-sonner";
import { inTauri, ipc } from "@/lib/ipc";
import { isMiniWindow } from "@/lib/miniWindow";
import { useSettingsStore } from "@/stores/settings";
import { useJobsStore } from "@/stores/jobs";
import { useModelsStore } from "@/stores/models";
import { useRecordingStore } from "@/stores/recording";
import { useSystemStore } from "@/stores/system";
import { useUpdatesStore } from "@/stores/updates";
import type { LocationRecovery } from "@/types/backend";

const settings = useSettingsStore();
const system = useSystemStore();
const jobs = useJobsStore();
const models = useModelsStore();
const recording = useRecordingStore();
const updates = useUpdatesStore();
const router = useRouter();
/** Set when the data folder was not found: only the recovery screen shows. */
const recovery = ref<LocationRecovery | null>(null);
const ready = ref(!inTauri());
/** This page runs in the mini window (src-tauri/src/mini_window.rs). */
const mini = isMiniWindow();
const miniReady = ref(false);

async function startMini() {
  await settings.load();
  await Promise.all([jobs.start(), models.start(), recording.start()]);
  miniReady.value = true;
}

onMounted(async () => {
  if (mini) return void startMini();
  if (inTauri()) recovery.value = await ipc.locationRecovery().catch(() => null);
  ready.value = true;
  if (recovery.value) return;
  await settings.load();
  // First launch: setup first. Skipping it is a choice made inside it.
  if (!settings.onboardingCompleted && inTauri()) await router.replace({ name: "onboarding" });
  await system.start();
  // "展開" in the mini window opens the page of what it showed.
  if (inTauri()) await listen<string>("mini://navigate", ({ payload }) => void router.push(payload));
  // Jobs run in the background whatever page is open; model names label them.
  // A recording keeps running whatever page is open.
  await Promise.all([jobs.start(), models.start(), recording.start()]);
  // A restore applied while starting is reported once.
  if (inTauri()) {
    const restored = await ipc.restoreResultTake().catch(() => null);
    if (restored?.ok) toast.success("已從備份還原", { description: `還原前的資料保留在 ${restored.kept}`, duration: 15000 });
    else if (restored) toast.error("還原沒有完成", { description: restored.message, duration: 15000 });
    const moved = await ipc.locationResultTake().catch(() => null);
    if (moved?.ok) {
      toast.success("資料已搬到新位置", {
        description: `現在使用 ${moved.to}。原本位置的資料仍保留，確認沒問題後可在「設定」→「資料儲存」刪除。`,
        duration: 15000,
      });
    } else if (moved) toast.error("搬移沒有完成", { description: moved.message, duration: 15000 });
  }
  // Once per start, unless turned off in Settings. Failures stay quiet here.
  const found = await updates.start().catch(() => null);
  if (found?.state === "available") {
    toast.info(`有新版本 ${found.version}`, {
      description: "可以在「設定」→「更新」下載並安裝。",
      duration: 15000,
      action: { label: "前往設定", onClick: () => router.push({ name: "settings" }) },
    });
  }
});
</script>

<template>
  <template v-if="mini"><MiniWindow v-if="miniReady" /></template>
  <RecoveryScreen v-else-if="recovery" :recovery="recovery" />
  <AppShell v-else-if="ready" />
</template>
