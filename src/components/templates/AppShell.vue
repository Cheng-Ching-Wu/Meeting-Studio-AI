<script setup lang="ts">
import AppSidebar from "@/components/patterns/AppSidebar.vue";
import StatusBar from "@/components/patterns/StatusBar.vue";
import { TooltipProvider } from "@/components/ui/tooltip";
import { Toaster } from "@/components/ui/sonner";
import { useSettingsStore } from "@/stores/settings";

const settings = useSettingsStore();
</script>

<template>
  <TooltipProvider :delay-duration="300">
    <div class="flex h-full flex-col">
      <div class="flex min-h-0 flex-1">
        <AppSidebar />
        <main class="min-w-0 flex-1 overflow-auto bg-background">
          <RouterView />
        </main>
      </div>
      <StatusBar />
    </div>
    <Toaster position="bottom-right" :theme="settings.resolvedTheme" rich-colors close-button />
  </TooltipProvider>
</template>
