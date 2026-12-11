<script setup lang="ts">
defineProps<{ title: string; description?: string }>();
</script>

<template>
  <header class="flex items-start justify-between gap-4 border-b border-border px-8 py-5">
    <div class="min-w-0">
      <h1 class="text-lg font-semibold tracking-tight">{{ title }}</h1>
      <p v-if="description" class="mt-1 text-sm text-muted-foreground">{{ description }}</p>
    </div>
    <div class="flex shrink-0 items-center gap-2"><slot name="actions" /></div>
  </header>
</template>
