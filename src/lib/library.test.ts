import { describe, expect, it } from "vitest";
import type { LibraryItem } from "@/types/backend";
import {
  activeFilterCount,
  canGenerateSummary,
  dateRangeProblem,
  highlightParts,
  meetingRoute,
  NO_FILTERS,
  routeTab,
  toQuery,
} from "./library";

const item: LibraryItem = {
  id: "m1",
  title: "週會",
  meetingDate: "2026-12-01",
  durationMs: 3_600_000,
  transcriptStatus: "done",
  createdAt: "2026-12-01T00:00:00Z",
  tags: [],
  summaryStatus: "none",
  isFavorite: false,
  isArchived: false,
  lastTab: "summary",
  speakerCount: 3,
  summaryPreview: null,
  hit: { source: "segment", count: 2, snippet: "…延後一週…", segmentId: "s9", startMs: 1000 },
};

describe("library", () => {
  it("sends only the filters that are set", () => {
    expect(toQuery(NO_FILTERS)).toEqual({ archived: "exclude", sort: "dateDesc", limit: 200 });
    const q = toQuery({ ...NO_FILTERS, text: "  QA ", tags: ["產品"], favoriteOnly: true, dateFrom: "2026-01-01" });
    expect(q).toEqual({ archived: "exclude", sort: "dateDesc", limit: 200, text: "QA", tags: ["產品"], favoriteOnly: true, dateFrom: "2026-01-01" });
  });

  it("counts active filters, not text or sort", () => {
    expect(activeFilterCount({ ...NO_FILTERS, text: "x", sort: "title" })).toBe(0);
    expect(activeFilterCount({ ...NO_FILTERS, dateFrom: "2026-01-01", dateTo: "2026-02-01", archived: "only", summaryStatus: ["none"] })).toBe(3);
  });

  it("checks the date range order", () => {
    expect(dateRangeProblem({ dateFrom: "2026-02-01", dateTo: "2026-01-01" })).toBeTruthy();
    expect(dateRangeProblem({ dateFrom: "2026-01-01", dateTo: "2026-01-01" })).toBeNull();
    expect(dateRangeProblem({ dateFrom: "", dateTo: "2026-01-01" })).toBeNull();
  });

  it("highlights every case-insensitive match", () => {
    expect(highlightParts("QA 說 qa 好", "qa")).toEqual([
      { text: "QA", match: true },
      { text: " 說 ", match: false },
      { text: "qa", match: true },
      { text: " 好", match: false },
    ]);
    expect(highlightParts("abc", " ")).toEqual([{ text: "abc", match: false }]);
    expect(highlightParts("", "a")).toEqual([]);
  });

  it("opens the remembered tab, or the asked one with the hit", () => {
    expect(meetingRoute(item)).toEqual({ name: "meeting", params: { id: "m1" }, query: { tab: "summary" } });
    expect(meetingRoute(item, "transcript", " 延後 ")).toEqual({
      name: "meeting", params: { id: "m1" }, query: { tab: "transcript", q: "延後", seg: "s9" },
    });
    expect(meetingRoute(item, "summary", "延後")).toEqual({ name: "meeting", params: { id: "m1" }, query: { tab: "summary" } });
  });

  it("reads the tab from the route defensively", () => {
    expect(routeTab("summary", "transcript")).toBe("summary");
    expect(routeTab(["summary"], "transcript")).toBe("transcript");
    expect(routeTab(undefined, "summary")).toBe("summary");
  });

  it("offers summary generation only when it can run", () => {
    expect(canGenerateSummary(item)).toBe(true);
    expect(canGenerateSummary({ transcriptStatus: "processing", summaryStatus: "none" })).toBe(false);
    expect(canGenerateSummary({ transcriptStatus: "done", summaryStatus: "done" })).toBe(false);
    expect(canGenerateSummary({ transcriptStatus: "done", summaryStatus: "failed" })).toBe(true);
  });
});
