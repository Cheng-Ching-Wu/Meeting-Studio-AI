import { createRouter, createWebHashHistory, type RouteRecordRaw } from "vue-router";

declare module "vue-router" {
  interface RouteMeta {
    /** i18n key of the page title */
    titleKey?: string;
    /** Full window, without sidebar and status bar (first-run setup). */
    bare?: boolean;
  }
}

const routes: RouteRecordRaw[] = [
  { path: "/", redirect: "/overview" },
  { path: "/overview", name: "overview", component: () => import("@/pages/OverviewPage.vue"), meta: { titleKey: "nav.overview" } },
  { path: "/new", name: "new-meeting", component: () => import("@/pages/NewMeetingPage.vue"), meta: { titleKey: "nav.newMeeting" } },
  { path: "/recording", name: "recording", component: () => import("@/pages/RecordingPage.vue"), meta: { titleKey: "nav.recording" } },
  { path: "/meetings/:id", name: "meeting", component: () => import("@/pages/MeetingPage.vue"), meta: { titleKey: "nav.history" } },
  { path: "/history", name: "history", component: () => import("@/pages/HistoryPage.vue"), meta: { titleKey: "nav.history" } },
  { path: "/vocabulary", name: "vocabulary", component: () => import("@/pages/VocabularyPage.vue"), meta: { titleKey: "nav.vocabulary" } },
  { path: "/templates", name: "templates", component: () => import("@/pages/TemplatesPage.vue"), meta: { titleKey: "nav.templates" } },
  { path: "/models", name: "models", component: () => import("@/pages/ModelsPage.vue"), meta: { titleKey: "nav.models" } },
  { path: "/settings", name: "settings", component: () => import("@/pages/SettingsPage.vue"), meta: { titleKey: "nav.settings" } },
  { path: "/welcome", name: "onboarding", component: () => import("@/pages/OnboardingPage.vue"), meta: { bare: true } },
  { path: "/:pathMatch(.*)*", redirect: "/overview" },
];

export const router = createRouter({
  // Hash history: the app is served from the Tauri asset protocol, not a web server.
  history: createWebHashHistory(),
  routes,
});
