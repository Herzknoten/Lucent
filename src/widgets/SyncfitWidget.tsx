// syncfit (Richard, 2026-12-09: « yes and both »): the send queue to rec-dev, shown from syncfit's own widget.json
// (pushed on change, no polling). The icon: accent while sending, a neutral count of files on their way (sent, rec-dev's
// receipt not in yet), amber when that receipt is late, red only when a send really failed (a non-zero exit, files
// refused), grey when the daemon is not running. No « queue » in anything shown (Richard, 2026-12-10: « queued » read
// as stuck behind another file).
// Drop files on the tile to send them; the flyout also sends the files copied in Explorer (paste).

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { ArrowUp, Check, ChevronRight, ClipboardPaste, Clock, FolderCog, FolderSync, Play, Power, TriangleAlert, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { FlyoutPage } from "../lib/motion";
import { SyncFoldersView, editText } from "./SyncFolders";
import { useSyncthingEdits } from "../lib/syncthingEdits";
import { errorMessage, ipc } from "../lib/ipc";
import { useLocalState, useNow, usePreview, useTelemetryDemand } from "../lib/hooks";
import { NOT_RUNNING, syncHeadline, type SyncHeadline } from "../lib/health";
import { lookNow, useHealth, useShowsSync } from "../lib/syncHealth";
import { CONFIRM_LATE_MS, clockOf, plainReason, sendFailed, sendPhase, sendSummary, syncfitRunning, useSyncfit } from "../lib/syncfit";
import type { SyncfitSend, SyncfitStatus, WidgetProps } from "../types/lucent";

const SAMPLE: SyncfitStatus = {
  found: true,
  supported: true,
  heartbeatAt: new Date().toISOString(),
  staleAfterS: 270,
  stopping: false,
  peerConnected: true,
  queue: { items: 2, bytes: 3_400_000, oldestAt: null, sending: true },
  lastReceiptAt: null,
  lastError: null,
  lastSend: { seq: 4, id: "s4", at: new Date().toISOString(), deadlineAt: null, finishedAt: new Date().toISOString(), itemsOmitted: 0, source: "explorer", files: 2, exit: 0, queued: 2, items: [], error: null },
  canSend: true,
  sendProblem: null,
};

function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 ** 2) return `${(n / 1024).toFixed(0)} KB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(1)} MB`;
  return `${(n / 1024 ** 3).toFixed(1)} GB`;
}

function ago(iso: string | null, nowMs: number): string {
  const at = iso ? Date.parse(iso) : NaN;
  if (!Number.isFinite(at)) return "never";
  const s = Math.max(0, (nowMs - at) / 1000);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} d ago`;
}

function baseName(p: string): string {
  return p.split(/[\\/]/).pop() || p;
}

const files = (n: number) => `${n} file${n === 1 ? "" : "s"}`;

const upper = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);

/** One send, by syncfit's own id. */
const sendKey = (x: SyncfitSend) => x.id ?? `${x.seq ?? ""}@${x.at ?? ""}`;

type Glance = { icon: typeof Check; color: string; title: string; detail: string; refused?: SyncfitSend["items"]; more?: number; also?: string };

/** The flyout's one answer to « did my files arrive »: a headline, one quiet line, and the files that did not go
 *  (Richard, 2026-12-22: « its too much info with same font and same space »). A failed send stays until it is
 *  dismissed or the next send. */
function glance(s: SyncfitStatus | null, shown: SyncfitSend | null, own: boolean, busy: boolean, late: boolean, link: SyncHeadline | null, dismissed: boolean, nowMs: number): Glance {
  const grey = "var(--lb-muted, #888)";
  const waiting = s?.queue?.items ?? 0;
  const away = s?.peerConnected === false;
  if (!s?.found) return { icon: Power, color: grey, title: "syncfit is not installed", detail: "Its status file was not found on this PC" };
  if (!s.supported) return { icon: Power, color: grey, title: "Herzbar needs an update", detail: "This syncfit is newer than Herzbar can read" };
  if (s.stopping) return { icon: Power, color: grey, title: "syncfit is restarting", detail: waiting ? `${files(waiting)} on the way` : "" };
  if (!syncfitRunning(s, nowMs)) {
    const seen = s.heartbeatAt ? `Last seen ${ago(s.heartbeatAt, nowMs)}` : "";
    return { icon: Power, color: grey, title: "syncfit is not running", detail: [waiting ? `${files(waiting)} on the way` : "", seen].filter(Boolean).join(" · ") };
  }
  const phase = sendPhase(shown, nowMs);
  const failure = !!shown && !dismissed && phase === "done" && sendFailed({ ...s, lastSend: shown }, nowMs);
  // Syncthing's own state comes after a failed send and before everything else: with
  // Syncthing down, « on the way » would not be true.
  const linkFirst = link && !failure;
  const linked = (l: SyncHeadline): Glance => ({
    icon: l.warn ? TriangleAlert : Clock,
    color: l.warn ? "var(--lb-amber)" : grey,
    title: l.title,
    detail: !waiting ? l.detail : l.blocks ? `${files(waiting)} waiting to go` : `${files(waiting)} ${late ? "not confirmed yet" : "on the way"} · ${l.detail}`,
  });
  if (!busy && phase !== "sending" && link?.blocks && linkFirst) return linked(link);
  if (busy || phase === "sending" || (s.queue?.sending && !link?.blocks)) {
    const n = waiting || shown?.files || 0;
    return { icon: ArrowUp, color: "var(--lb-accent)", title: !busy && n ? `Sending ${files(n)}` : "Sending…", detail: !busy && waiting ? bytes(s.queue!.bytes) : "" };
  }
  if (link && linkFirst) return linked(link);
  if (shown && failure) {
    const refused = shown.items.filter((i) => i.state !== "queued");
    const total = shown.files ?? shown.items.length;
    const missed = Math.max(total - shown.queued, refused.length);
    // One reason for all of them is said once, on the quiet line; different reasons go beside their files.
    const reasons = new Set(refused.map((i) => plainReason(i.reason ?? i.state)));
    const why = reasons.size > 1 ? "" : (reasons.values().next().value ?? plainReason(shown.error));
    return {
      icon: TriangleAlert,
      color: "var(--lb-red)",
      title: missed === 0 ? "Not sent" : shown.queued > 0 ? `${missed} of ${total} files not sent` : `${files(missed)} not sent`,
      detail: [why && why !== "could not send" ? upper(why) : "", ago(shown.at, nowMs), waiting ? `${waiting} on the way` : ""].filter(Boolean).join(" · "),
      refused,
      more: shown.itemsOmitted ?? 0,
      also: link?.warn ? link.title : undefined,
    };
  }
  if (late)
    return {
      icon: Clock,
      color: "var(--lb-amber)",
      title: waiting ? `${files(waiting)} not confirmed yet` : "Not confirmed yet",
      detail: [away ? "rec-dev is offline" : "", s.queue?.oldestAt ? `sent ${ago(s.queue.oldestAt, nowMs)}` : ""].filter(Boolean).join(" · ") || "rec-dev has not answered",
    };
  if (waiting) return { icon: ArrowUp, color: "var(--lb-accent)", title: `${files(waiting)} on the way`, detail: [bytes(s.queue!.bytes), away ? "rec-dev is offline" : "", s.queue!.oldestAt ? `sent ${ago(s.queue!.oldestAt, nowMs)}` : ""].filter(Boolean).join(" · ") };
  // Sent from here a moment ago; syncfit's own count follows.
  if (own && shown && !(s.lastReceiptAt && s.lastReceiptAt >= (shown.finishedAt ?? shown.at ?? "")) && nowMs - Date.parse(shown.at ?? "") < 60_000)
    return { icon: ArrowUp, color: "var(--lb-accent)", title: `${files(shown.queued)} on the way`, detail: "" };
  if (away) return { icon: Clock, color: grey, title: "rec-dev is offline", detail: "Files you send go out when it is back" };
  if (s.lastReceiptAt) return { icon: Check, color: "var(--lb-green)", title: "Everything arrived", detail: `Last file ${ago(s.lastReceiptAt, nowMs)}` };
  return { icon: Check, color: grey, title: "Ready to send", detail: "" };
}

export function SyncfitWidget({ span }: WidgetProps) {
  const preview = usePreview();
  const live = useSyncfit();
  const s = preview ? SAMPLE : live;
  const nowMs = useNow(30_000);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  // The flyout's second page: Syncthing's folders (SyncFolders.tsx).
  const [folders, setFolders] = useState(false);
  const [dropping, setDropping] = useState(false);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [mine, setMine] = useState<SyncfitSend | null>(null);
  // A failed send stays red until « Dismiss » (Richard, 2026-12-23: the separate icon's warning belongs in this tile);
  // before build 231 opening the flyout was enough, and those stay dismissed.
  const [seenSeq] = useLocalState<number>("lucent.syncfit.seenSeq", 0);
  const [dismissedId, setDismissedId] = useLocalState<string>("lucent.syncfit.dismissed", "");
  const isDismissed = (x: SyncfitSend | null | undefined) => !!x && (sendKey(x) === dismissedId || (x.seq != null && x.seq <= seenSeq));

  const running = syncfitRunning(s, nowMs);
  const phase = sendPhase(s?.lastSend, nowMs);
  // Red only for a real failure; a send whose process never reported back is « not confirmed », amber.
  const failed = phase !== "unfinished" && sendFailed(s, nowMs) && !isDismissed(s?.lastSend);
  const queue = s?.queue ?? null;
  const oldest = queue?.oldestAt ? Date.parse(queue.oldestAt) : NaN;
  const late = (queue?.items ?? 0) > 0 && ((Number.isFinite(oldest) && nowMs - oldest > CONFIRM_LATE_MS) || phase === "unfinished");

  const send = (paths: string[] | null) => {
    setBusy(true);
    setProblem(null);
    ipc
      .syncfitSend(paths)
      .then(setMine, (e) => {
        const why = plainReason(errorMessage(e));
        setProblem(why === "could not send" ? "" : upper(why));
      })
      .finally(() => setBusy(false));
  };

  // Files dragged onto the tile go to syncfit (positions are physical px).
  useEffect(() => {
    if (preview) return;
    const inside = (p: { x: number; y: number }) => {
      const r = cardRef.current?.getBoundingClientRect();
      const x = p.x / devicePixelRatio;
      const y = p.y / devicePixelRatio;
      return !!r && x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
    };
    const off = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type === "leave") return setDropping(false);
      const over = inside(payload.position);
      if (payload.type !== "drop") return setDropping(over);
      setDropping(false);
      if (over && payload.paths.length > 0) send(payload.paths);
    });
    return () => void off.then((f) => f());
  }, [preview]);

  // Syncthing's own state: this tile is the only place that shows it (Richard, 2026-12-22). The Health tile's look.
  useTelemetryDemand();
  const health = useHealth(!preview);
  const link = running ? syncHeadline(health) : null;
  useShowsSync(!preview && running);
  // rec-dev came or went, by syncfit's word, or the flyout opened: look now, not at the next five minutes.
  const peer = s?.peerConnected ?? null;
  useEffect(() => {
    if (!preview && (open || peer !== null)) void lookNow();
  }, [open, peer, preview]);
  const [starting, setStarting] = useState(false);
  const startSyncthing = () => {
    setStarting(true);
    ipc
      .syncthingStart()
      .catch((e) => setProblem(errorMessage(e)))
      .finally(() => {
        void lookNow().finally(() => setStarting(false));
      });
  };

  const sendingNow = phase === "sending" || busy || (!!queue?.sending && !link?.blocks);
  const state = !s?.found ? "absent" : !running ? "off" : failed ? "failed" : sendingNow ? "sending" : link ? (link.warn ? "trouble" : "wait") : late ? "late" : "idle";
  const color =
    state === "failed" ? "var(--lb-red)" : state === "late" || state === "trouble" ? "var(--lb-amber)" : state === "sending" || dropping ? "var(--lb-accent)" : state === "idle" ? "var(--lb-text)" : "var(--lb-muted, #888)";
  const hint = s?.peerConnected === false ? "rec-dev is not connected right now" : "rec-dev confirms once the files have landed";
  const waiting = queue?.items ?? 0;
  // « Sync my edits »: a badge while a deck is open or its edits are going out (Richard, 2026-12-10: « how od i know
  // its waiting and syccing later »).
  const edits = useSyncthingEdits();
  const holdText = edits.map((e) => `${editText(e)} (${e.label})`).join("\n");
  const moving = edits.some((e) => e.phase === "syncing" || e.phase === "saving");
  const editColor = moving ? "var(--lb-accent)" : "var(--lb-amber)";
  const short = (e: (typeof edits)[number]) =>
    e.phase === "syncing" ? `⇅ Syncing ${e.file}…` : e.phase === "saving" ? `⇅ OneDrive saving ${e.file}…` : e.phase === "closed" ? `✎ Waiting on ${e.file}` : `✎ Editing ${e.file}`;
  const last = s?.lastSend ?? null;
  const status = !s?.found
    ? "syncfit is not installed"
    : !s.supported
      ? "syncfit is newer than this Herzbar"
      : s.stopping
        ? "syncfit is restarting"
        : !running
          ? "syncfit is not running"
          : sendingNow
            ? "Sending…"
            : failed && last
              ? sendSummary(last, s.lastReceiptAt)
              : link
                ? link.title
              : late
                ? `Not confirmed yet: ${hint}`
                : waiting
                  ? `Sent, waiting for rec-dev: ${waiting} file${waiting === 1 ? "" : "s"} on the way`
                  : s.lastReceiptAt
                    ? `Received by rec-dev ✓ ${clockOf(s.lastReceiptAt)}`
                    : "Nothing on the way";
  const shown = mine && (!last || (mine.at ?? "") >= (last.at ?? "")) ? mine : last;
  const g: Glance =
    problem != null && !busy
      ? { icon: TriangleAlert, color: "var(--lb-red)", title: "Not sent", detail: problem }
      : glance(s, shown, shown === mine, busy, late, link, isDismissed(shown), nowMs);
  const mixed = new Set(g.refused?.map((i) => plainReason(i.reason ?? i.state))).size > 1;
  const hidden = Math.max(0, (g.refused?.length ?? 0) - 4) + (g.more ?? 0);
  // syncfit's own trouble, unless it recovered (a restart that is over, or files that arrived since).
  const trouble = running && s?.lastError && !/restart|stall|ceiling/i.test(s.lastError.message) && (s.lastError.at ?? "") > (s.lastReceiptAt ?? "") ? s.lastError : null;

  return (
    <>
      <WidgetCard span={span} cardRef={cardRef} title={`syncfit: ${status}${holdText ? `\n${holdText}` : ""}`} onClick={() => setOpen((o) => !o)} className="cursor-pointer">
        <div className="relative flex h-full items-center justify-center gap-1.5" data-testid="syncfit" data-state={state} style={{ transform: dropping ? "scale(1.08)" : undefined, transition: "transform 160ms" }}>
          <span className="relative shrink-0">
            <FolderSync size={17} strokeWidth={2.2} className={state === "sending" ? "lb-stack-pulse" : undefined} style={{ color }}  />
            {span === "1x1" && (waiting > 0 || failed || state === "trouble") && (
              <span
                className="absolute -end-2 -top-1.5 min-w-[14px] rounded-full px-1 text-center text-[9px] font-bold leading-[14px]"
                style={failed ? { background: "var(--lb-red)", color: "#fff" } : { background: "var(--lb-track)", color: late || state === "trouble" ? "var(--lb-amber)" : "var(--lb-text)" }}
                title={failed || state === "trouble" ? undefined : `${waiting} on the way`}
              >
                {failed || state === "trouble" ? "!" : waiting}
              </span>
            )}
          </span>
          {span === "1x1" && edits.length > 0 && !failed && (
            <span
              className="absolute bottom-0.5 end-0.5 rounded-full px-1 text-[9px] font-bold leading-[13px]"
              style={{ background: "var(--lb-track)", color: editColor }}
              data-testid="syncfit-edits"
            >
              {moving ? "⇅" : "✎"}
              {edits.length > 1 ? edits.length : ""}
            </span>
          )}
          {span !== "1x1" && (
            <span className="min-w-0 truncate text-[12px] font-semibold" style={!failed && edits.length > 0 ? { color: editColor } : (state === "late" || state === "trouble") ? { color: "var(--lb-amber)" } : undefined}>
              {failed ? "Not sent" : edits.length ? (edits.length === 1 ? short(edits[0]) : `${moving ? "⇅" : "✎"} ${edits.length} files`) : !running ? "Off" : sendingNow ? "Sending…" : link ? link.title : late ? "Not confirmed yet" : waiting ? `${waiting} on the way` : s?.lastReceiptAt ? "Received ✓" : "Ready"}
            </span>
          )}
        </div>
      </WidgetCard>
      <Popover
        anchor={cardRef}
        open={open}
        onClose={() => {
          setOpen(false);
          setFolders(false);
          setProblem(null);
        }}
        width={folders ? 360 : 300}
        testId="syncfit-flyout"
      >
        <FlyoutPage id={folders ? "folders" : "main"}>
        {folders ? (
          <SyncFoldersView open={open} onBack={() => setFolders(false)} />
        ) : (
        <>
        <div className="flex items-center gap-3 px-1.5 pb-3 pt-1.5" data-testid="syncfit-glance" title={s?.lastReceiptAt ? `Last file received by rec-dev at ${clockOf(s.lastReceiptAt)}` : undefined}>
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full" style={{ color: g.color, background: `color-mix(in srgb, ${g.color} 18%, transparent)` }}>
            <g.icon size={18} strokeWidth={2.4} className={state === "sending" || busy ? "lb-stack-pulse" : undefined} />
          </span>
          <div className="min-w-0 flex-1">
            <div className="truncate text-[14px] font-semibold leading-[19px]">{g.title}</div>
            {g.detail && <div className="line-clamp-2 text-[11.5px] leading-[16px] lb-muted" title={g.detail}>{g.detail}</div>}
          </div>
        </div>
        {!!g.refused?.length && (
          <div className="mx-1.5 mb-3 flex flex-col gap-2 rounded-lg px-3 py-2.5" style={{ background: "var(--lb-card)" }} data-testid="syncfit-refused">
            {g.refused.slice(0, 4).map((i) => (
              <div key={i.path} className="min-w-0" title={`${i.path}\n${i.reason ?? i.state}`}>
                <div className="truncate text-[12px] leading-[16px]">{baseName(i.path)}</div>
                {mixed && <div className="truncate text-[10.5px] leading-[14px] lb-muted">{upper(plainReason(i.reason ?? i.state))}</div>}
              </div>
            ))}
            {hidden > 0 && <div className="text-[10.5px] lb-muted">and {hidden} more</div>}
          </div>
        )}
        {g.also && (
          <div className="flex items-center gap-2 px-1.5 pb-3 text-[11.5px]" style={{ color: "var(--lb-amber)" }}>
            <TriangleAlert size={13} className="shrink-0" /> {g.also}
          </div>
        )}
        {trouble && (
          <div className="px-1.5 pb-3 text-[11.5px]" style={{ color: "var(--lb-red)" }} title={trouble.message}>
            syncfit had a problem {ago(trouble.at, nowMs)}
          </div>
        )}
        <div className="flex flex-col gap-0.5 pt-1.5" style={{ borderTop: "1px solid var(--lb-card-border)" }}>
          {g.color === "var(--lb-red)" && (
            <button
              className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-lg border-none bg-transparent px-2 py-2 text-start text-[12px]"
              onClick={() => {
                if (problem != null) setProblem(null);
                else if (shown) setDismissedId(sendKey(shown));
              }}
              data-testid="syncfit-dismiss"
            >
              <X size={15} className="shrink-0" />
              Dismiss
            </button>
          )}
          {link?.title === NOT_RUNNING && (
            <button
              className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-lg border-none bg-transparent px-2 py-2 text-start text-[12px] disabled:opacity-45"
              disabled={starting}
              onClick={startSyncthing}
              data-testid="syncfit-start-syncthing"
            >
              <Play size={15} className="shrink-0" />
              {starting ? "Starting…" : "Start Syncthing"}
            </button>
          )}
          <button
            className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-lg border-none bg-transparent px-2 py-2 text-start text-[12px] disabled:opacity-45"
            disabled={preview || busy || !s?.canSend}
            title={s?.canSend ? "Sends the files you copied in Explorer (Ctrl+C). You can also drop files on the syncfit tile." : `Sending unavailable: ${s?.sendProblem ?? "syncfit not found"}`}
            onClick={() => send(null)}
          >
            <ClipboardPaste size={15} className="shrink-0" />
            Send copied files
          </button>
          <button
            className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-lg border-none bg-transparent px-2 py-2 text-start text-[12px]"
            title="Pause, add and organize the synced folders"
            onClick={() => setFolders(true)}
            data-testid="sync-folders-open"
          >
            <FolderCog size={15} className="shrink-0" />
            Sync folders
            <ChevronRight size={14} className="ms-auto shrink-0 lb-muted" />
          </button>
        </div>
        </>
        )}
        </FlyoutPage>
      </Popover>
    </>
  );
}
