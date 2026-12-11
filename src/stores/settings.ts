import { defineStore } from "pinia";
import { computed, ref, watch } from "vue";
import { usePreferredDark } from "@vueuse/core";
import { inTauri, ipc } from "@/lib/ipc";
import type { ThemePreference } from "@/types/backend";

const THEMES: ThemePreference[] = ["dark", "light", "system"];

export const useSettingsStore = defineStore("settings", () => {
  const theme = ref<ThemePreference>("dark");
  const loaded = ref(false);
  /** First-run setup finished (or dismissed). False until settings are read. */
  const onboardingCompleted = ref(false);
  const prefersDark = usePreferredDark();

  const resolvedTheme = computed<"dark" | "light">(() =>
    theme.value === "dark" || (theme.value === "system" && prefersDark.value) ? "dark" : "light",
  );

  function applyTheme() {
    const dark = resolvedTheme.value === "dark";
    document.documentElement.classList.toggle("dark", dark);
    document.documentElement.style.colorScheme = dark ? "dark" : "light";
  }

  async function load() {
    if (inTauri()) {
      const all = await ipc.settingsGetAll();
      const t = all["appearance.theme"];
      if (typeof t === "string" && THEMES.includes(t as ThemePreference)) theme.value = t as ThemePreference;
      onboardingCompleted.value = all["onboarding.completed"] === true;
    }
    loaded.value = true;
    applyTheme();
  }

  async function setTheme(t: ThemePreference) {
    theme.value = t;
    if (inTauri()) await ipc.settingsSet("appearance.theme", t);
  }

  async function setOnboardingCompleted(done: boolean) {
    if (inTauri()) await ipc.settingsSet("onboarding.completed", done);
    onboardingCompleted.value = done;
  }

  watch([theme, prefersDark], applyTheme);

  return { theme, resolvedTheme, loaded, onboardingCompleted, load, setTheme, setOnboardingCompleted };
});
