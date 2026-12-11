<script setup lang="ts">
// Same artwork as the application icon (src-tauri/icons/source/app-icon.svg):
// keep the two in sync when either changes.
const bars = [
  { x: 256, y1: 440, y2: 584, color: "#5AC9A6" },
  { x: 384, y1: 336, y2: 688, color: "#86A6FF" },
  { x: 512, y1: 248, y2: 776, color: "#637CE5" },
  { x: 640, y1: 360, y2: 664, color: "#B8A0F4" },
  { x: 768, y1: 464, y2: 560, color: "#86A6FF" },
];
</script>

<template>
  <svg viewBox="48 48 928 928" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
    <defs>
      <linearGradient id="app-logo-bg" x1="0" y1="0" x2="0" y2="1">
        <stop offset="0" stop-color="#1B2030" />
        <stop offset="1" stop-color="#121620" />
      </linearGradient>
    </defs>
    <rect x="48" y="48" width="928" height="928" rx="216" fill="url(#app-logo-bg)" />
    <rect x="50" y="50" width="924" height="924" rx="214" fill="none" stroke="#2A303D" stroke-width="4" />
    <g stroke-linecap="round" stroke-width="104" fill="none">
      <line v-for="b in bars" :key="b.x" :x1="b.x" :y1="b.y1" :x2="b.x" :y2="b.y2" :stroke="b.color" />
    </g>
  </svg>
</template>
