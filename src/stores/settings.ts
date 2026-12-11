import { defineStore } from "pinia";
import { ref, watch } from "vue";
import { usePreferredDark } from "@vueuse/core";
import { inTauri, ipc } from "@/lib/ipc";
import type { ThemePreference } from "@/types/backend";

const THEMES: ThemePreference[] = ["dark", "light", "system"];

export const useSettingsStore = defineStore("settings", () => {
  const theme = ref<ThemePreference>("dark");
  const loaded = ref(false);
  const prefersDark = usePreferredDark();

  function applyTheme() {
    const dark = theme.value === "dark" || (theme.value === "system" && prefersDark.value);
    document.documentElement.classList.toggle("dark", dark);
    document.documentElement.style.colorScheme = dark ? "dark" : "light";
  }

  async function load() {
    if (inTauri()) {
      const all = await ipc.settingsGetAll();
      const t = all["appearance.theme"];
      if (typeof t === "string" && THEMES.includes(t as ThemePreference)) theme.value = t as ThemePreference;
    }
    loaded.value = true;
    applyTheme();
  }

  async function setTheme(t: ThemePreference) {
    theme.value = t;
    if (inTauri()) await ipc.settingsSet("appearance.theme", t);
  }

  watch([theme, prefersDark], applyTheme);

  return { theme, loaded, load, setTheme };
});
