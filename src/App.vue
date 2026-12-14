<script setup lang="ts">
import { onMounted } from "vue";
import { useRouter } from "vue-router";
import "vue-sonner/style.css";
import AppShell from "@/components/templates/AppShell.vue";
import { toast } from "vue-sonner";
import { inTauri, ipc } from "@/lib/ipc";
import { useSettingsStore } from "@/stores/settings";
import { useJobsStore } from "@/stores/jobs";
import { useModelsStore } from "@/stores/models";
import { useRecordingStore } from "@/stores/recording";
import { useSystemStore } from "@/stores/system";

const settings = useSettingsStore();
const system = useSystemStore();
const jobs = useJobsStore();
const models = useModelsStore();
const recording = useRecordingStore();
const router = useRouter();

onMounted(async () => {
  await settings.load();
  // First launch: setup first. Skipping it is a choice made inside it.
  if (!settings.onboardingCompleted && inTauri()) await router.replace({ name: "onboarding" });
  await system.start();
  // Jobs run in the background whatever page is open; model names label them.
  // A recording keeps running whatever page is open.
  await Promise.all([jobs.start(), models.start(), recording.start()]);
  // A restore applied while starting is reported once.
  if (inTauri()) {
    const restored = await ipc.restoreResultTake().catch(() => null);
    if (restored?.ok) toast.success("已從備份還原", { description: `還原前的資料保留在 ${restored.kept}`, duration: 15000 });
    else if (restored) toast.error("還原沒有完成", { description: restored.message, duration: 15000 });
  }
});
</script>

<template>
  <AppShell />
</template>
