// Contexts (Richard, 2026-12-09): the bar reshapes with where he is. A tile can be marked « at the desk only » or
// « away only »; "auto" reads the context from the screens (two or more connected = at the desk, pushed on every
// display change), and the bar's menu can pin it. No Wi-Fi name or location is read.

import { useSyncExternalStore } from "react";
import { ipc, subscribe } from "./ipc";
import type { LayoutItem, Span } from "../types/lucent";

export type BarContext = "desk" | "away";

let screens = 1;
let started = false;
const listeners = new Set<() => void>();

function set(n: number) {
  if (typeof n !== "number" || n === screens) return;
  screens = n;
  listeners.forEach((l) => l());
}

function start() {
  if (started || typeof window === "undefined") return;
  started = true;
  subscribe("displays:changed", set);
  void ipc
    .displayCount()
    .then(set)
    .catch(() => undefined);
}

export function contextFrom(setting: string | undefined, screenCount: number): BarContext {
  if (setting === "desk" || setting === "away") return setting;
  return screenCount >= 2 ? "desk" : "away";
}

/** The active context for a setting ("auto" | "desk" | "away"). */
export function useBarContext(setting: string | undefined): BarContext {
  start();
  const n = useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => screens,
  );
  return contextFrom(setting, n);
}

/** Layout memory (build 134): a size picked on the laptop alone is kept apart from the one picked at the desk. */
export function spanIn(item: LayoutItem, context: BarContext): Span {
  return context === "away" && item.awaySpan ? item.awaySpan : item.span;
}

/** The layout item with a new size for this context only. */
export function withSpan(item: LayoutItem, context: BarContext, span: Span): LayoutItem {
  return context === "away" ? { ...item, awaySpan: span } : { ...item, span };
}

export function shownIn(item: LayoutItem, context: BarContext): boolean {
  return !item.only || item.only === context;
}
