<script setup lang="ts">
// Opens in the system browser. A plain <a href> would navigate the app's own
// window away. Allowed hosts are limited in src-tauri/capabilities/default.json.
import { ExternalLink as Icon } from "@lucide/vue";
import { toast } from "vue-sonner";
import { openUrl } from "@tauri-apps/plugin-opener";

const props = defineProps<{ href: string }>();

async function open() {
  try {
    await openUrl(props.href);
  } catch {
    toast.error("無法開啟瀏覽器", { description: props.href });
  }
}
</script>

<template>
  <button
    type="button"
    class="inline-flex items-center gap-1 rounded-sm text-primary underline-offset-4 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
    @click="open"
  >
    <slot />
    <Icon class="size-3" aria-hidden="true" />
    <span class="sr-only">（在瀏覽器開啟）</span>
  </button>
</template>
