// Which tiles the main bar holds right now, for tiles that adapt to their neighbours (the Now slot leaves the top
// task to the Tasks tile when both are on the bar: Richard removed Now on 2026-12-09 for showing it twice).

import { useSyncExternalStore } from "react";

let ids = new Set<string>();
const listeners = new Set<() => void>();

export function setBarWidgets(next: string[]): void {
  const set = new Set(next);
  if (set.size === ids.size && [...set].every((id) => ids.has(id))) return;
  ids = set;
  listeners.forEach((l) => l());
}

export function useBarHas(widgetId: string): boolean {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => ids.has(widgetId),
  );
}
