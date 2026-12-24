// Window-local reactive store fed by backend events, bridged onto the EventBus.

import { useSyncExternalStore } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { bus } from "./EventBus";
import { ipc, isExtraDock, subscribe } from "../lib/ipc";
import { setTimeFormat, startTimeFormatted } from "../lib/format";
import { normalizeLang, setActiveLang } from "../i18n";
import type {
  AiUsageData,
  CalendarData,
  DockLayout,
  DockPosition,
  MediaState,
  ProviderId,
  ProviderResult,
  RevenueData,
  Settings,
  TelemetrySample,
  UpcomingEvent,
} from "../types/lucent";

export const AI_PROVIDERS: ProviderId[] = ["claude", "chatgpt", "gemini", "grok", "deepseek", "glm"];
export const REVENUE_PROVIDERS: ProviderId[] = ["stripe", "polar", "dodo", "datafast"];

export const EMPTY_MEDIA: MediaState = {
  available: false,
  title: "",
  artist: "",
  album: "",
  status: "",
  sourceApp: "",
  isLiner: false,
  thumbnail: null,
  canNext: false,
  canPrevious: false,
  durationMs: 0,
  positionMs: 0,
  positionAt: 0,
  canSeek: false,
};

export interface HubState {
  settings: Settings | null;
  providers: Partial<Record<ProviderId, ProviderResult>>;
  telemetry: TelemetrySample[];
  media: MediaState;
  dockLayout: DockLayout | null;
  position: DockPosition;
  fullscreen: boolean;
  /** The PC is locked or its screens are off. */
  away: boolean;
}

const TELEMETRY_HISTORY = 60;

let state: HubState = {
  settings: null,
  providers: {},
  telemetry: [],
  media: EMPTY_MEDIA,
  dockLayout: null,
  position: "bottom",
  fullscreen: false,
  away: false,
};

const listeners = new Set<() => void>();

export function getHub(): HubState {
  return state;
}

export function setHub(patch: Partial<HubState>): void {
  // Formatters and non-React code follow the language as soon as settings arrive.
  if (patch.settings) {
    setTimeFormat(patch.settings.timeFormat);
    setActiveLang(normalizeLang(patch.settings.language));
  }
  state = { ...state, ...patch };
  for (const l of Array.from(listeners)) l();
}

function subscribeHub(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useHub<T>(selector: (s: HubState) => T): T {
  return useSyncExternalStore(subscribeHub, () => selector(state));
}

/** Nobody can see the dock: slid away, or the PC is locked or dark. For timers and drawing, not for alerts. */
export const unseen = (s: HubState): boolean => s.fullscreen || s.away;

function acceptProvider(result: ProviderResult): void {
  setHub({ providers: { ...state.providers, [result.id]: result } });
  bus.emit("provider:update", result);
  if (result.data && AI_PROVIDERS.includes(result.id)) {
    bus.emit("ai:usage", { providerId: result.id, data: result.data as AiUsageData, status: result.status });
  }
  if (result.data && REVENUE_PROVIDERS.includes(result.id)) {
    bus.emit("revenue:update", { providerId: result.id, data: result.data as RevenueData, status: result.status });
  }
  if (result.id === "calendar") emitCalendarTick();
}

export function upcomingEvents(now = Date.now()): UpcomingEvent[] {
  const data = state.providers.calendar?.data as CalendarData | null | undefined;
  if (!data?.events) return [];
  const nowDate = new Date(now);
  return data.events
    .filter((event) => new Date(event.end).getTime() > now)
    .map((event) => {
      const start = new Date(event.start);
      return {
        event,
        minutesUntil: (start.getTime() - now) / 60000,
        // Written out only when read (a renewal toast): the tick runs every 5 s over up to 100 events.
        get startTimeFormatted() {
          return startTimeFormatted(start, event.allDay, nowDate);
        },
      };
    })
    .sort((a, b) => a.minutesUntil - b.minutesUntil);
}

function emitCalendarTick(): void {
  const now = Date.now();
  bus.emit("calendar:tick", { now, upcoming: upcomingEvents(now) });
}

/** Wire this window to the backend. `calendarTicks` drives automations (dock window only). */
export function startHub(options: { calendarTicks?: boolean } = {}): () => void {
  const cleanups: Array<() => void> = [];

  void ipc.getSettings().then((settings) => setHub({ settings, position: settings.position }));
  void ipc.getProviders().then((list) => list.forEach(acceptProvider));
  void ipc.mediaState().then((media) => {
    setHub({ media });
    bus.emit("media:state", media);
  });

  cleanups.push(subscribe("settings:changed", (settings) => setHub({ settings, position: settings.position })));
  cleanups.push(subscribe("provider:update", acceptProvider));
  cleanups.push(
    subscribe("telemetry:sample", (sample) => {
      // Nobody sees it: keep the bus fed but skip the 1 Hz widget re-render.
      if (unseen(state)) {
        state = { ...state, telemetry: [...state.telemetry, sample].slice(-TELEMETRY_HISTORY) };
        bus.emit("telemetry:sample", sample);
        return;
      }
      const telemetry = [...state.telemetry, sample].slice(-TELEMETRY_HISTORY);
      setHub({ telemetry });
      bus.emit("telemetry:sample", sample);
    }),
  );
  cleanups.push(
    subscribe("media:state", ({ coverKept, ...incoming }) => {
      // The backend leaves an unchanged cover out of the event: keep the one already here.
      const media = coverKept ? { ...incoming, thumbnail: state.media.thumbnail } : incoming;
      setHub({ media });
      bus.emit("media:state", media);
    }),
  );
  cleanups.push(
    subscribe("dock:position-changed", (position) => {
      setHub({ position });
      bus.emit("dock:position-changed", position);
    }),
  );
  cleanups.push(subscribe("dock:layout", (dockLayout) => setHub({ dockLayout, position: dockLayout.position })));
  // `fullscreen` in the hub means "dock slid away": a fullscreen app, or auto-hide (dock window only).
  const isDock = new URLSearchParams(window.location.search).get("window") === "dock" && !isExtraDock;
  let fullscreenApp = false;
  let autoHidden = false;
  let away = false;
  const applyHidden = () => {
    const fullscreen = fullscreenApp || (isDock && autoHidden);
    if (fullscreen === state.fullscreen && away === state.away) return;
    // Pauses CSS animations (index.css) along with the timers gated on `unseen`. A toast keeps its own while away:
    // its way out must not wait for somebody to come back.
    document.documentElement.dataset.hidden = String(fullscreen || (away && (isDock || isExtraDock)));
    setHub({ fullscreen, away });
  };
  // A pointer over the page means somebody is here, whatever Windows said last.
  const seen = () => {
    away = false;
    window.removeEventListener("pointermove", seen);
    applyHidden();
  };
  cleanups.push(() => window.removeEventListener("pointermove", seen));
  cleanups.push(
    subscribe("presence:away", (v) => {
      away = v;
      if (v) window.addEventListener("pointermove", seen);
      else window.removeEventListener("pointermove", seen);
      applyHidden();
    }),
  );
  cleanups.push(
    subscribe("dock:fullscreen", (v) => {
      // An extra dock is hidden by the backend for a fullscreen app on its own screen only.
      if (isExtraDock) return;
      fullscreenApp = v;
      applyHidden();
    }),
  );
  cleanups.push(
    subscribe("dock:autohide", (v) => {
      autoHidden = v;
      applyHidden();
    }),
  );
  if (isExtraDock) {
    const label = getCurrentWindow().label;
    cleanups.push(
      subscribe("dock:autohide-extra", ([l, v]) => {
        if (l !== label) return;
        fullscreenApp = v;
        applyHidden();
      }),
    );
  }

  if (options.calendarTicks) {
    const timer = window.setInterval(emitCalendarTick, 5000);
    cleanups.push(() => window.clearInterval(timer));
  }

  return () => cleanups.forEach((c) => c());
}
