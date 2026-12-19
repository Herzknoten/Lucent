/**
 * Portable browser storage (build 95, the move to a new laptop). WebView storage stays with the old profile, so the
 * dock mirrors Herzbar's own localStorage keys into the backend (exported with the settings), and every page start
 * writes back what is missing before the first render. Right after an import (`force`) the imported values win.
 */
import { invoke } from "@tauri-apps/api/core";

const PREFIXES = ["lucent.", "winglass.", "wg-ai-burn-"];
const MIRROR_MS = 30_000;

interface WebState {
  items: Record<string, string>;
  force: boolean;
}

export function portableKey(key: string): boolean {
  return PREFIXES.some((p) => key.startsWith(p)) && key.length <= 200;
}

function snapshot(): Record<string, string> {
  const out: Record<string, string> = {};
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const k = localStorage.key(i);
      if (k && portableKey(k)) out[k] = localStorage.getItem(k) ?? "";
    }
  } catch {
    /* storage unavailable */
  }
  return out;
}

/** Fills browser storage from the backend copy; waits at most `timeoutMs` so a slow backend never blocks the page. */
export async function hydrateWebState(isDock: boolean, timeoutMs = 800): Promise<void> {
  try {
    const state = await Promise.race([
      invoke<WebState>("web_state_get"),
      new Promise<null>((r) => setTimeout(() => r(null), timeoutMs)),
    ]);
    if (!state) return;
    for (const [k, v] of Object.entries(state.items)) {
      if (!portableKey(k) || typeof v !== "string") continue;
      if (state.force || localStorage.getItem(k) === null) localStorage.setItem(k, v);
    }
    if (state.force && isDock) await invoke("web_state_ack");
  } catch {
    /* not in Tauri (preview) or storage unavailable */
  }
}

/** Dock only: keeps the backend copy current (every 30 s when changed, and on close). */
export function startWebStateMirror(): void {
  let last = "";
  const push = () => {
    const items = snapshot();
    const text = JSON.stringify(items);
    if (text === last) return;
    last = text;
    invoke("web_state_set", { items }).catch(() => {
      last = "";
    });
  };
  setTimeout(push, 5_000);
  setInterval(push, MIRROR_MS);
  window.addEventListener("beforeunload", push);
}
