import { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import { getHub, setHub, unseen, useHub } from "../engine/DataHub";
import { SAMPLE_MEDIA, SAMPLE_PROVIDER_DATA, sampleTelemetry } from "../widgets/samples";
import { ipc } from "./ipc";
import { staleLabel } from "./stale";
import type { MediaState, ProviderId, ProviderResult, Settings, TelemetrySample } from "../types/lucent";

/** True inside the widget picker: hooks fall back to sample data so previews are never empty. */
export const PreviewContext = createContext(false);

export function usePreview(): boolean {
  return useContext(PreviewContext);
}

/**
 * Wall clock that re-renders every `intervalMs` (0 = frozen: a stopped timer needs no ticks). Ticks land
 * just after wall-clock multiples of the interval, so a minute readout on `useNow(60_000)` flips on time.
 * While the dock is hidden behind a fullscreen app, or the PC is locked or dark, nobody can see the result, so the timer stops unless
 * `essential`, e.g. a running Pomodoro that must still notice its deadline.
 */
export function useNow(intervalMs = 1000, essential = false): number {
  const [now, setNow] = useState(() => Date.now());
  const hidden = useHub(unseen);
  const paused = intervalMs <= 0 || (hidden && !essential);
  useEffect(() => {
    if (paused) return;
    let timer = 0;
    const tick = () => {
      const t = Date.now();
      setNow(t);
      // +4 ms: a timer fired a hair early must not land just before the boundary it was aiming at.
      timer = window.setTimeout(tick, intervalMs - (t % intervalMs) + 4);
    };
    tick();
    return () => window.clearTimeout(timer);
  }, [intervalMs, paused]);
  return now;
}

/**
 * Value of `load()` refreshed every `everyMs` while `enabled`; paused while the dock is hidden behind
 * a fullscreen app or the PC is locked or dark. `load` must be a stable function (an `ipc.*` method).
 */
export function usePolled<T>(load: () => Promise<T>, everyMs: number, enabled: boolean): [T | null, (v: T) => void] {
  const [value, setValue] = useState<T | null>(null);
  const hidden = useHub(unseen);
  useEffect(() => {
    if (!enabled || hidden) return;
    let alive = true;
    let inFlight = false;
    // An unchanged answer keeps the current value: no re-render of the widget (and its flyout) every tick.
    // One request at a time: a slow answer is not stacked under the next tick's.
    const run = () => {
      if (inFlight) return;
      inFlight = true;
      void load()
        .then((v) => alive && setValue((prev) => (prev !== null && JSON.stringify(prev) === JSON.stringify(v) ? prev : v)))
        .catch(() => undefined)
        .finally(() => (inFlight = false));
    };
    run();
    const timer = window.setInterval(run, everyMs);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [load, everyMs, enabled, hidden]);
  return [value, setValue];
}

export function useSettings(): Settings | null {
  return useHub((s) => s.settings);
}

export async function patchSettings(mutate: (s: Settings) => Settings): Promise<Settings | null> {
  const current = getHub().settings ?? (await ipc.getSettings());
  const next = mutate(structuredClone(current));
  setHub({ settings: next });
  return ipc.updateSettings(next);
}

export interface ProviderView<T> {
  status: ProviderResult["status"] | "loading";
  data: T | null;
  error: string | null;
  fetchedAt: number | null;
  isSample: boolean;
  /** « as of 14:05 » when the service stopped answering and this is its last good data; null while current. */
  stale: string | null;
}

export function useProvider<T>(id: ProviderId): ProviderView<T> {
  const preview = usePreview();
  const result = useHub((s) => s.providers[id]);
  const pollMinutes = useHub((s) => s.settings?.providers?.pollMinutes ?? 5);
  return useMemo(() => {
    if (result?.data) {
      return { status: result.status, data: result.data as T, error: result.error, fetchedAt: result.fetchedAt, isSample: false, stale: staleLabel(result, pollMinutes, Date.now()) };
    }
    if (preview && SAMPLE_PROVIDER_DATA[id]) {
      return { status: "simulated", data: SAMPLE_PROVIDER_DATA[id] as T, error: null, fetchedAt: null, isSample: true, stale: null };
    }
    if (!result) return { status: "loading", data: null, error: null, fetchedAt: null, isSample: false, stale: null };
    return { status: result.status, data: null, error: result.error, fetchedAt: result.fetchedAt, isSample: false, stale: null };
    // Every failed refresh brings a new `result`, so the age is judged again each time.
  }, [result, preview, id, pollMinutes]);
}

const SAMPLE_TELEMETRY = sampleTelemetry();

/** Mounted live telemetry readers in this window; the backend samples only while some window has one. */
let telemetryReaders = 0;
let gpuReaders = 0;

/** While `shown`, this window displays a GPU reading: the backend collects its (costly) counters every sample. */
export function useGpuDemand(shown: boolean): void {
  const preview = usePreview();
  useEffect(() => {
    if (preview || !shown) return;
    if (gpuReaders++ === 0) void ipc.setGpuDemand(true).catch(() => undefined);
    return () => {
      if (--gpuReaders === 0) void ipc.setGpuDemand(false).catch(() => undefined);
    };
  }, [preview, shown]);
}

/** Samples keep coming while this is mounted, without a render for each (listen on the bus). */
export function useTelemetryDemand(): void {
  const preview = usePreview();
  useEffect(() => {
    if (preview) return;
    if (telemetryReaders++ === 0) void ipc.setTelemetryDemand(true).catch(() => undefined);
    return () => {
      if (--telemetryReaders === 0) void ipc.setTelemetryDemand(false).catch(() => undefined);
    };
  }, [preview]);
}

export function useTelemetry(): TelemetrySample[] {
  const preview = usePreview();
  const live = useHub((s) => s.telemetry);
  useTelemetryDemand();
  return preview && live.length < 2 ? SAMPLE_TELEMETRY : live;
}

/** The latest sample's `keys` only: renders when one of them changes, not at every sample. `keys` holds plain values. */
export function useTelemetryFields<K extends keyof TelemetrySample>(keys: readonly K[]): Pick<TelemetrySample, K> | undefined {
  const preview = usePreview();
  const kept = useRef<TelemetrySample | undefined>(undefined);
  useTelemetryDemand();
  return useHub((s) => {
    const list = preview && s.telemetry.length < 2 ? SAMPLE_TELEMETRY : s.telemetry;
    const next = list[list.length - 1];
    const prev = kept.current;
    if (!prev || !next || keys.some((k) => !Object.is(prev[k], next[k]))) kept.current = next;
    return kept.current;
  });
}

export function useMedia(): MediaState {
  const preview = usePreview();
  const media = useHub((s) => s.media);
  return preview && !media.available ? SAMPLE_MEDIA : media;
}

/** Persisted per-widget UI state (pomodoro progress, stopwatch, etc.).
 *  Existing keys keep their `winglass.` prefix: renaming one would drop the state saved before the Herzbar rename. */
/** `shared`: a change in another window (the bar on the second screen) counts here too. */
export function useLocalState<T>(key: string, initial: T, shared = false): [T, (v: T | ((p: T) => T)) => void] {
  const [value, setValue] = useState<T>(() => {
    try {
      const raw = window.localStorage.getItem(key);
      return raw ? (JSON.parse(raw) as T) : initial;
    } catch {
      return initial;
    }
  });
  const set = (v: T | ((p: T) => T)) => {
    setValue((prev) => {
      const next = typeof v === "function" ? (v as (p: T) => T)(prev) : v;
      try {
        window.localStorage.setItem(key, JSON.stringify(next));
      } catch {
        /* storage unavailable: state stays in memory */
      }
      return next;
    });
  };
  useEffect(() => {
    if (!shared) return;
    const onStorage = (e: StorageEvent) => {
      if (e.key !== key || e.newValue === null) return;
      try {
        setValue(JSON.parse(e.newValue) as T);
      } catch {
        /* not ours */
      }
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [key, shared]);
  return [value, set];
}

// ---------------------------------------------------------------------------------------------
// Graph ranges (iStat Menus style): every curve can show the last minute, hour, day, week or month.
// ---------------------------------------------------------------------------------------------

export type GraphRange = "minute" | "hour" | "day" | "week" | "month";
export const GRAPH_RANGES: { value: GraphRange; label: string; caption: string }[] = [
  { value: "minute", label: "1m", caption: "last minute" },
  { value: "hour", label: "1h", caption: "last hour" },
  { value: "day", label: "1d", caption: "last 24 hours" },
  { value: "week", label: "1w", caption: "last 7 days" },
  { value: "month", label: "1mo", caption: "last 30 days" },
];
const RANGE_EVENT = "lucent:graph-range";

function readRange(key: string): GraphRange {
  try {
    const v = window.localStorage.getItem(`lucent.range.${key}`);
    return GRAPH_RANGES.some((r) => r.value === v) ? (v as GraphRange) : "minute";
  } catch {
    return "minute";
  }
}

/** The range chosen for one popup's graphs (`key`), shared with the bar curve that popup belongs to and with the
 *  other monitors' bars. */
export function useGraphRange(key: string): [GraphRange, (r: GraphRange) => void] {
  const [range, setRange] = useState<GraphRange>(() => readRange(key));
  useEffect(() => {
    const sync = () => setRange(readRange(key));
    const onStorage = (e: StorageEvent) => {
      if (e.key === `lucent.range.${key}`) sync();
    };
    window.addEventListener(RANGE_EVENT, sync);
    window.addEventListener("storage", onStorage);
    return () => {
      window.removeEventListener(RANGE_EVENT, sync);
      window.removeEventListener("storage", onStorage);
    };
  }, [key]);
  const set = (r: GraphRange) => {
    try {
      window.localStorage.setItem(`lucent.range.${key}`, r);
    } catch {
      /* the choice then lasts this session */
    }
    setRange(r);
    window.dispatchEvent(new Event(RANGE_EVENT));
  };
  return [range, set];
}

/** `metric` over `range`: the live samples for the last minute, the saved history (history.rs) for longer ranges. */
export function useMetricSeries(metric: string, range: GraphRange, live: number[]): number[] {
  const preview = usePreview();
  const [stored, setStored] = useState<{ key: string; values: number[] } | null>(null);
  const key = `${metric}:${range}`;
  useEffect(() => {
    if (range === "minute" || preview) return;
    let alive = true;
    const load = () =>
      ipc
        .metricHistory(metric, range)
        .then((rows) => alive && setStored({ key, values: rows.map((r) => r[1]) }))
        .catch(() => undefined);
    void load();
    const id = window.setInterval(load, range === "hour" ? 30_000 : 300_000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [metric, range, preview, key]);
  if (range === "minute") return live;
  return stored?.key === key ? stored.values : [];
}
