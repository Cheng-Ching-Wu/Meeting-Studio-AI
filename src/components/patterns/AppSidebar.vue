<script setup lang="ts">
import { useI18n } from "vue-i18n";
import {
  BookText,
  Boxes,
  FilePlus2,
  History,
  LayoutDashboard,
  LayoutTemplate,
  Mic,
  Settings,
} from "@lucide/vue";
import type { Component } from "vue";
import AppLogo from "@/components/patterns/AppLogo.vue";
import { formatClock } from "@/lib/format";
import { useRecordingStore } from "@/stores/recording";

const { t } = useI18n();
const rec = useRecordingStore();

interface NavItem {
  to: string;
  key: string;
  icon: Component;
}

// V1 navigation (spec 6.2). No to-do page and no global summary page by design.
const main: NavItem[] = [
  { to: "/overview", key: "nav.overview", icon: LayoutDashboard },
  { to: "/new", key: "nav.newMeeting", icon: FilePlus2 },
  { to: "/recording", key: "nav.recording", icon: Mic },
  { to: "/history", key: "nav.history", icon: History },
];
const manage: NavItem[] = [
  { to: "/vocabulary", key: "nav.vocabulary", icon: BookText },
  { to: "/templates", key: "nav.templates", icon: LayoutTemplate },
  { to: "/models", key: "nav.models", icon: Boxes },
  { to: "/settings", key: "nav.settings", icon: Settings },
];
</script>

<template>
  <nav
    class="flex w-56 shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground"
    aria-label="主要導覽"
  >
    <div class="flex h-12 items-center gap-2 px-4">
      <AppLogo class="size-6 shrink-0" />
      <span class="text-sm font-semibold tracking-tight">{{ t("app.name") }}</span>
    </div>

    <div class="flex flex-1 flex-col gap-4 overflow-y-auto px-2 py-2">
      <ul class="flex flex-col gap-0.5">
        <li v-for="item in main" :key="item.to">
          <RouterLink
            :to="item.to"
            class="flex items-center gap-2.5 rounded-md px-2.5 py-1.5 text-sm text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
            active-class="!bg-sidebar-accent !text-sidebar-accent-foreground font-medium"
          >
            <component :is="item.icon" class="size-4" aria-hidden="true" />
            {{ t(item.key) }}
            <span
              v-if="item.to === '/recording' && rec.view"
              class="ml-auto flex items-center gap-1.5 font-mono text-xs tabular-nums"
              :class="rec.view.paused ? 'text-warning' : 'text-destructive'"
              :aria-label="rec.view.paused ? '錄音已暫停' : '錄音中'"
            >
              <span class="size-2 rounded-full bg-current" :class="rec.view.paused ? '' : 'animate-pulse'" aria-hidden="true" />
              {{ formatClock(rec.view.recordedMs) }}
            </span>
          </RouterLink>
        </li>
      </ul>

      <ul class="flex flex-col gap-0.5 border-t border-sidebar-border pt-4">
        <li v-for="item in manage" :key="item.to">
          <RouterLink
            :to="item.to"
            class="flex items-center gap-2.5 rounded-md px-2.5 py-1.5 text-sm text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
            active-class="!bg-sidebar-accent !text-sidebar-accent-foreground font-medium"
          >
            <component :is="item.icon" class="size-4" aria-hidden="true" />
            {{ t(item.key) }}
          </RouterLink>
        </li>
      </ul>
    </div>
  </nav>
</template>
