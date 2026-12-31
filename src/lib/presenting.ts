// Presenting mode (Richard, 2026-12-09): Ctrl+Alt+Shift+P or the bar's menu. The backend holds the flag and tells
// every window; this mirrors it and marks <html data-presenting>, which the CSS uses to blank sensitive tiles.

import { useSyncExternalStore } from "react";
import { ipc, subscribe } from "./ipc";

let presenting = false;
/** Set by hand (shortcut, menu): every bar. */
let manual = false;
/** Build 119: this bar's monitor is being shared in a meeting (backend `presenting:auto`, per window). */
let auto = false;
let started = false;
const listeners = new Set<() => void>();

function apply() {
  const on = manual || auto;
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
  subscribe("presenting:changed", (on) => ((manual = on), apply()));
  subscribe("presenting:auto", (on) => ((auto = on), apply()));
  void ipc
    .getPresenting()
    .then((on) => ((manual = on), apply()))
    .catch(() => undefined);
  void ipc
    .presentingAuto()
    .then((on) => ((auto = on), apply()))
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
