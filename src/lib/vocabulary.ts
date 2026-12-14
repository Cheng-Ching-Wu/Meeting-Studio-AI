// Vocabulary page helpers (F-07).

import type { VocabularyEntry, VocabularyKind } from "@/types/backend";

export const KIND_ORDER: VocabularyKind[] = ["replace", "prompt", "protect"];

export const KIND_LABEL: Record<VocabularyKind, string> = {
  prompt: "辨識提示詞",
  replace: "替換規則",
  protect: "保留詞",
};

export const KIND_HINT: Record<VocabularyKind, string> = {
  prompt: "辨識時提醒模型可能出現的詞，例如人名、產品名、專案代號。詞會依加入順序送出，總長約 400 字為上限。",
  replace: "辨識後把常錯的寫法換成正確的，例如「拍森」→「Python」。比對的是轉成繁體後的文字；替換文字留空，就是刪除這個詞。",
  protect: "原樣保留，不做簡繁轉換，例如「QQ音乐」這類固定寫法。",
};

/** Entries of one kind matching a search (term, replacement, note) and category. */
export function filterEntries(
  entries: readonly VocabularyEntry[],
  kind: VocabularyKind,
  query: string,
  category: string | null,
): VocabularyEntry[] {
  const q = query.trim().toLowerCase();
  return entries.filter(
    (e) =>
      e.kind === kind &&
      (category === null || (e.category ?? "") === category) &&
      (!q || [e.term, e.replacement ?? "", e.note ?? ""].some((f) => f.toLowerCase().includes(q))),
  );
}

/** Categories in use, sorted; "" stands for entries without one. */
export function categoriesOf(entries: readonly VocabularyEntry[]): string[] {
  return [...new Set(entries.map((e) => e.category ?? ""))].sort((a, b) =>
    a === "" ? 1 : b === "" ? -1 : a.localeCompare(b, "zh-Hant"),
  );
}

export function countByKind(entries: readonly VocabularyEntry[]): Record<VocabularyKind, number> {
  const out: Record<VocabularyKind, number> = { prompt: 0, replace: 0, protect: 0 };
  for (const e of entries) out[e.kind]++;
  return out;
}
