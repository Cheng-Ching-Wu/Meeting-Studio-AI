<script setup lang="ts">
import { onMounted } from "vue";
import { useRouter } from "vue-router";
import "vue-sonner/style.css";
import AppShell from "@/components/templates/AppShell.vue";
import { inTauri } from "@/lib/ipc";
import { useSettingsStore } from "@/stores/settings";
import { useJobsStore } from "@/stores/jobs";
import { useModelsStore } from "@/stores/models";
import { useSystemStore } from "@/stores/system";

const settings = useSettingsStore();
const system = useSystemStore();
const jobs = useJobsStore();
const models = useModelsStore();
const router = useRouter();

onMounted(async () => {
  await settings.load();
  // First launch: setup first. Skipping it is a choice made inside it.
  if (!settings.onboardingCompleted && inTauri()) await router.replace({ name: "onboarding" });
  await system.start();
  // Jobs run in the background whatever page is open; model names label them.
  await Promise.all([jobs.start(), models.start()]);
});
</script>

<template>
  <AppShell />
</template>
