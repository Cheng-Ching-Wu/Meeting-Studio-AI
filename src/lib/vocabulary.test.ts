import { describe, expect, it } from "vitest";
import { categoriesOf, countByKind, filterEntries } from "./vocabulary";
import type { VocabularyEntry } from "@/types/backend";

function e(id: string, kind: VocabularyEntry["kind"], term: string, extra: Partial<VocabularyEntry> = {}): VocabularyEntry {
  return {
    id,
    kind,
    term,
    replacement: null,
    category: null,
    caseSensitive: false,
    wholeWord: false,
    enabled: true,
    note: null,
    createdAt: "",
    updatedAt: "",
    ...extra,
  };
}

const list = [
  e("1", "replace", "拍森", { replacement: "Python", category: "程式" }),
  e("2", "replace", "瑞克特", { replacement: "React", category: "程式" }),
  e("3", "replace", "欸", { replacement: "", note: "贅字" }),
  e("4", "prompt", "Meeting Studio", { category: "產品" }),
];

describe("vocabulary", () => {
  it("filters by kind, search text and category", () => {
    expect(filterEntries(list, "replace", "", null).map((x) => x.id)).toEqual(["1", "2", "3"]);
    expect(filterEntries(list, "replace", "python", null).map((x) => x.id)).toEqual(["1"]);
    expect(filterEntries(list, "replace", "贅字", null).map((x) => x.id)).toEqual(["3"]);
    expect(filterEntries(list, "replace", "", "程式").map((x) => x.id)).toEqual(["1", "2"]);
    expect(filterEntries(list, "replace", "", "").map((x) => x.id)).toEqual(["3"]);
  });

  it("lists categories with the uncategorised last, and counts kinds", () => {
    expect(categoriesOf(list)).toEqual(["產品", "程式", ""]);
    expect(countByKind(list)).toEqual({ prompt: 1, replace: 3, protect: 0 });
  });
});
