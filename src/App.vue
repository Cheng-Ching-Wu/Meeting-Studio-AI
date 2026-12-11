<script setup lang="ts">
import { onMounted } from "vue";
import "vue-sonner/style.css";
import AppShell from "@/components/templates/AppShell.vue";
import { useSettingsStore } from "@/stores/settings";
import { useSystemStore } from "@/stores/system";

const settings = useSettingsStore();
const system = useSystemStore();

onMounted(async () => {
  await settings.load();
  await system.start();
});
</script>

<template>
  <AppShell />
</template>
