<script setup lang="ts">
import AppSidebar from "@/components/patterns/AppSidebar.vue";
import StatusBar from "@/components/patterns/StatusBar.vue";
import RecordingCloseDialog from "@/components/recording/RecordingCloseDialog.vue";
import { TooltipProvider } from "@/components/ui/tooltip";
import { Toaster } from "@/components/ui/sonner";
import { useRoute } from "vue-router";
import { useSettingsStore } from "@/stores/settings";

const settings = useSettingsStore();
const route = useRoute();
</script>

<template>
  <TooltipProvider :delay-duration="300">
    <RouterView v-if="route.meta.bare" />
    <div v-else class="flex h-full flex-col">
      <div class="flex min-h-0 flex-1">
        <AppSidebar />
        <main class="min-w-0 flex-1 overflow-auto bg-background">
          <RouterView />
        </main>
      </div>
      <StatusBar />
    </div>
    <RecordingCloseDialog />
    <Toaster position="bottom-right" :theme="settings.resolvedTheme" rich-colors close-button />
  </TooltipProvider>
</template>
