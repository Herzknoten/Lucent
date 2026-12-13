// Presenting mode (Richard, 2026-12-09): Ctrl+Alt+Shift+P or the bar's menu. The backend holds the flag and tells
// every window; this mirrors it and marks <html data-presenting>, which the CSS uses to blank sensitive tiles.

import { useSyncExternalStore } from "react";
import { ipc, subscribe } from "./ipc";

let presenting = false;
let started = false;
const listeners = new Set<() => void>();

function set(on: boolean) {
  presenting = on;
  if (typeof document !== "undefined") {
    if (on) document.documentElement.dataset.presenting = "";
    else delete document.documentElement.dataset.presenting;
  }
  listeners.forEach((l) => l());
}

function start() {
  if (started || typeof window === "undefined") return;
  started = true;
  subscribe("presenting:changed", (on) => set(on));
  void ipc
    .getPresenting()
    .then(set)
    .catch(() => undefined);
}

export function usePresenting(): boolean {
  start();
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => presenting,
  );
}

/** Tiles whose content stays private on a shared screen. */
export const SENSITIVE_WIDGETS = new Set([
  "now",
  "claude-sessions",
  "sticky",
  "todoist",
  "todos",
  "calendar",
  "day-timeline",
  "gmail",
  "stripe",
  "polar",
  "dodo",
  "datafast",
  "claude",
  "chatgpt",
  "gemini",
  "grok",
  "deepseek",
  "glm",
  "clipboard",
  "notes",
  "x",
  "youtube",
  "instagram",
  "tiktok",
  "github",
  "pull-requests",
  "alerts",
  "stack-feed",
  "recent",
  "api-counter",
  "leetcode",
  "screen-time",
]);
