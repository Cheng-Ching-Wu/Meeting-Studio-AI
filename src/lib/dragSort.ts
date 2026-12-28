// Sorting a list by dragging a handle, with pointer events: Tauri's native
// file drop owns the HTML drag events on Windows. Rows carry `data-sort-index`.
import { ref } from "vue";

/** `list` in a new order, with the item at `from` now at `to`. */
export function moved<T>(list: T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= list.length || to >= list.length) return list;
  const out = list.slice();
  out.splice(to, 0, ...out.splice(from, 1));
  return out;
}

export function useDragSort(move: (from: number, to: number) => void) {
  const dragging = ref<number | null>(null);
  const target = ref<number | null>(null);

  function start(index: number, event: PointerEvent) {
    if (!event.isPrimary || event.button !== 0 || !(event.currentTarget instanceof HTMLElement)) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    dragging.value = index;
    target.value = index;
  }

  function over(event: PointerEvent) {
    if (dragging.value === null) return;
    const row = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("[data-sort-index]");
    target.value = row ? Number(row.dataset.sortIndex) : null;
  }

  function cancel() {
    dragging.value = null;
    target.value = null;
  }

  function drop(event: PointerEvent) {
    over(event);
    if (dragging.value !== null && target.value !== null) move(dragging.value, target.value);
    cancel();
  }

  return { dragging, target, start, over, drop, cancel };
}
