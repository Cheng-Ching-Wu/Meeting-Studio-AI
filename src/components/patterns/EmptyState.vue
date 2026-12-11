<script setup lang="ts">
import type { Component } from "vue";

defineProps<{ icon?: Component; title: string; description?: string }>();
</script>

<template>
  <div class="flex flex-col items-center justify-center gap-3 px-6 py-16 text-center">
    <div v-if="icon" class="flex size-11 items-center justify-center rounded-lg border border-border bg-card">
      <component :is="icon" class="size-5 text-muted-foreground" aria-hidden="true" />
    </div>
    <div>
      <p class="text-sm font-medium">{{ title }}</p>
      <p v-if="description" class="mt-1 max-w-md text-sm text-muted-foreground">{{ description }}</p>
    </div>
    <div class="flex gap-2"><slot /></div>
  </div>
</template>
