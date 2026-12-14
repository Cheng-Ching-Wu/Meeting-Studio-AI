// History page helpers (F-10): filter state, query building, hit display.

import type { RouteLocationRaw } from "vue-router";
import type { LibraryItem, LibraryQuery, SearchHit, SummaryStatus, TranscriptStatus, WorkspaceTab } from "@/types/backend";

export const SUMMARY_STATUS_LABEL: Record<SummaryStatus, string> = {
  none: "尚無摘要",
  queued: "等待摘要",
  processing: "摘要中",
  done: "已摘要",
  failed: "摘要失敗",
  stale: "摘要待更新",
};

export const HIT_SOURCE_LABEL: Record<SearchHit["source"], string> = {
  title: "標題",
  segment: "逐字稿",
  summary: "摘要",
};

export interface LibraryFilters {
  text: string;
  dateFrom: string;
  dateTo: string;
  tags: string[];
  transcriptStatus: TranscriptStatus[];
  summaryStatus: SummaryStatus[];
  favoriteOnly: boolean;
  archived: "exclude" | "only" | "include";
  sort: "dateDesc" | "dateAsc" | "title";
}

export const NO_FILTERS: LibraryFilters = {
  text: "",
  dateFrom: "",
  dateTo: "",
  tags: [],
  transcriptStatus: [],
  summaryStatus: [],
  favoriteOnly: false,
  archived: "exclude",
  sort: "dateDesc",
};

export function toQuery(f: LibraryFilters, limit = 200): LibraryQuery {
  const q: LibraryQuery = { archived: f.archived, sort: f.sort, limit };
  const text = f.text.trim();
  if (text) q.text = text;
  if (f.dateFrom) q.dateFrom = f.dateFrom;
  if (f.dateTo) q.dateTo = f.dateTo;
  if (f.tags.length) q.tags = [...f.tags];
  if (f.transcriptStatus.length) q.transcriptStatus = [...f.transcriptStatus];
  if (f.summaryStatus.length) q.summaryStatus = [...f.summaryStatus];
  if (f.favoriteOnly) q.favoriteOnly = true;
  return q;
}

/** Filters set apart from search text and sort, for the badge on the filter button. */
export function activeFilterCount(f: LibraryFilters): number {
  return [
    f.dateFrom || f.dateTo,
    f.tags.length,
    f.transcriptStatus.length,
    f.summaryStatus.length,
    f.favoriteOnly,
    f.archived !== "exclude",
  ].filter(Boolean).length;
}

/** A date range the backend will accept: from must not be after to. */
export function dateRangeProblem(f: Pick<LibraryFilters, "dateFrom" | "dateTo">): string | null {
  return f.dateFrom && f.dateTo && f.dateFrom > f.dateTo ? "開始日期不能晚於結束日期" : null;
}

export interface TextPart {
  text: string;
  match: boolean;
}

/** Splits `text` around case-insensitive occurrences of `needle`, for highlighting. */
export function highlightParts(text: string, needle: string): TextPart[] {
  const n = needle.trim();
  if (!n) return text ? [{ text, match: false }] : [];
  const lower = text.toLowerCase();
  const target = n.toLowerCase();
  const parts: TextPart[] = [];
  let from = 0;
  for (let at = lower.indexOf(target); at >= 0; at = lower.indexOf(target, at + target.length)) {
    if (at > from) parts.push({ text: text.slice(from, at), match: false });
    parts.push({ text: text.slice(at, at + target.length), match: true });
    from = at + target.length;
  }
  if (from < text.length) parts.push({ text: text.slice(from), match: false });
  return parts;
}

/**
 * Where a meeting opens: the asked-for tab, else the one last open. A
 * search hit in the transcript also carries the query and the segment, so
 * the workspace can highlight and scroll to it.
 */
export function meetingRoute(item: LibraryItem, tab?: WorkspaceTab, searchText?: string): RouteLocationRaw {
  const target = tab ?? item.lastTab;
  const query: Record<string, string> = { tab: target };
  const text = searchText?.trim();
  if (text && target === "transcript") {
    query.q = text;
    if (item.hit?.segmentId) query.seg = item.hit.segmentId;
  }
  return { name: "meeting", params: { id: item.id }, query };
}

/** Reads `?tab=` safely; anything else falls back to the remembered tab. */
export function routeTab(value: unknown, fallback: WorkspaceTab): WorkspaceTab {
  return value === "transcript" || value === "summary" ? value : fallback;
}

/** True when the summary can be generated now: a finished transcript and no summary yet or a failed one. */
export function canGenerateSummary(item: Pick<LibraryItem, "transcriptStatus" | "summaryStatus">): boolean {
  return item.transcriptStatus === "done" && (item.summaryStatus === "none" || item.summaryStatus === "failed");
}

/** For a 「select all」 checkbox: none, some or all of the shown ids picked. */
export function selectionState(shown: string[], selected: ReadonlySet<string>): "none" | "some" | "all" {
  const n = shown.filter((id) => selected.has(id)).length;
  return n === 0 ? "none" : n === shown.length ? "all" : "some";
}

/** Drops picked ids that are no longer listed (after a filter or delete). */
export function keepListed(selected: ReadonlySet<string>, shown: string[]): Set<string> {
  const listed = new Set(shown);
  return new Set([...selected].filter((id) => listed.has(id)));
}

/** What a batch flag action does, given the picked meetings: favourite all unless all already are. */
export function batchFlag(items: Pick<LibraryItem, "isFavorite" | "isArchived">[], flag: "isFavorite" | "isArchived"): boolean {
  return !items.every((i) => i[flag]);
}

export interface DateGroup<T> {
  /** YYYY-MM-DD */
  date: string;
  label: string;
  items: T[];
}

const WEEKDAY = ["日", "一", "二", "三", "四", "五", "六"];

function localDate(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

/** 「今天」「昨天」「12 月 10 日（週四）」, with the year when it is not this year. */
export function dateGroupLabel(date: string, now = new Date()): string {
  const [y, m, d] = date.split("-").map(Number);
  if (!y || !m || !d) return date;
  const today = localDate(now);
  const yesterday = localDate(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1));
  if (date === today) return "今天";
  if (date === yesterday) return "昨天";
  const weekday = WEEKDAY[new Date(y, m - 1, d).getDay()];
  const day = `${m} 月 ${d} 日（週${weekday}）`;
  return y === now.getFullYear() ? day : `${y} 年 ${day}`;
}

/** Consecutive items with the same meeting date, in the order given. */
export function groupByDate<T extends { meetingDate: string }>(items: T[], now = new Date()): DateGroup<T>[] {
  const groups: DateGroup<T>[] = [];
  for (const item of items) {
    const last = groups[groups.length - 1];
    if (last && last.date === item.meetingDate) last.items.push(item);
    else groups.push({ date: item.meetingDate, label: dateGroupLabel(item.meetingDate, now), items: [item] });
  }
  return groups;
}

/** Local 「HH:mm」 of an ISO timestamp, e.g. when the meeting was added. */
export function localTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}
