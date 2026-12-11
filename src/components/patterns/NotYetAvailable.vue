<script setup lang="ts">
import { Construction } from "@lucide/vue";
import EmptyState from "./EmptyState.vue";
import PageHeader from "./PageHeader.vue";

// Honest placeholder for pages whose features are scheduled for a later phase.
// It must not show sample data.
defineProps<{ title: string; phase: string; summary: string }>();
</script>

<template>
  <div>
    <PageHeader :title="title" />
    <EmptyState
      :icon="Construction"
      title="此功能尚在開發中"
      :description="`${summary}（預計於 ${phase} 完成）`"
    />
  </div>
</template>
