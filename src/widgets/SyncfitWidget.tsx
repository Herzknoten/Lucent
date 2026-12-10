// syncfit (Richard, 2026-12-09: « yes and both »): the send queue to rec-dev, shown from syncfit's own widget.json
// (pushed on change, no polling). The icon: accent while sending, a count while items wait, red when the last send
// (from Explorer's right-click or from Lucent) left something behind, grey when the daemon is not running.
// Drop files on the tile to send them; the flyout also sends the files copied in Explorer (paste).

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { ClipboardPaste, FolderSync } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { errorMessage, ipc } from "../lib/ipc";
import { useLocalState, useNow, usePreview } from "../lib/hooks";
import { sendFailed, sendPhase, syncfitRunning, useSyncfit } from "../lib/syncfit";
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

const SOURCE: Record<string, string> = { explorer: "Explorer", lucent: "Lucent", "drop-window": "drop window", cli: "the command line" };

export function SyncfitWidget({ span }: WidgetProps) {
  const preview = usePreview();
  const live = useSyncfit();
  const s = preview ? SAMPLE : live;
  const nowMs = useNow(30_000);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [dropping, setDropping] = useState(false);
  const [note, setNote] = useState<{ text: string; error: boolean } | null>(null);
  const [mine, setMine] = useState<SyncfitSend | null>(null);
  // The last failed send stays red until it is seen (the flyout opened).
  const [seenSeq, setSeenSeq] = useLocalState<number>("lucent.syncfit.seenSeq", 0);

  const running = syncfitRunning(s, nowMs);
  const phase = sendPhase(s?.lastSend, nowMs);
  const failed = sendFailed(s, nowMs) && (s?.lastSend?.seq ?? 1) > seenSeq;
  const queue = s?.queue ?? null;

  useEffect(() => {
    if (open && s?.lastSend?.seq != null) setSeenSeq(s.lastSend.seq);
  }, [open, s?.lastSend?.seq, setSeenSeq]);

  const send = (paths: string[] | null) => {
    setNote({ text: "Handing to syncfit…", error: false });
    ipc.syncfitSend(paths).then(
      (r) => {
        setMine(r);
        const left = (r.files ?? r.items.length) - r.queued;
        setNote({ text: `${r.queued} queued${left > 0 ? `, ${left} refused` : ""}`, error: left > 0 });
      },
      (e) => setNote({ text: errorMessage(e), error: true }),
    );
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

  const state = !s?.found ? "absent" : !running ? "off" : failed ? "failed" : queue?.sending || phase === "sending" ? "sending" : "idle";
  const color =
    state === "failed" ? "var(--lb-red)" : state === "sending" || dropping ? "var(--lb-accent)" : state === "idle" ? "var(--lb-text)" : "var(--lb-muted, #888)";
  const waiting = queue?.items ?? 0;
  const status = !s?.found
    ? "not installed"
    : !s.supported
      ? "newer syncfit than this Lucent reads"
      : !running
        ? "not running"
        : failed
          ? phase === "unfinished" ? "last send did not finish" : "last send failed"
          : phase === "sending"
            ? "sending"
          : queue == null
            ? "queue unknown"
            : waiting
              ? `${waiting} waiting, ${bytes(queue.bytes)}${queue.sending ? ", sending" : ""}`
              : "all delivered";
  const last = s?.lastSend ?? null;
  const shown = mine && (!last || (mine.at ?? "") >= (last.at ?? "")) ? mine : last;
  const refused = shown?.items.filter((i) => i.state !== "queued") ?? [];

  return (
    <>
      <WidgetCard span={span} cardRef={cardRef} title={`syncfit: ${status}`} onClick={() => setOpen((o) => !o)} className="cursor-pointer">
        <div className="flex h-full items-center justify-center gap-1.5" data-testid="syncfit" data-state={state} style={{ transform: dropping ? "scale(1.08)" : undefined, transition: "transform 160ms" }}>
          <span className="relative shrink-0">
            <FolderSync size={17} strokeWidth={2.2} style={{ color, animation: state === "sending" ? "lb-pulse 1.6s ease-in-out infinite" : undefined }}  />
            {span === "1x1" && (waiting > 0 || failed) && (
              <span className="absolute -end-2 -top-1.5 min-w-[14px] rounded-full px-1 text-center text-[9px] font-bold leading-[14px]" style={{ background: failed ? "var(--lb-red)" : "var(--lb-accent)", color: "#fff" }}>
                {failed ? "!" : waiting}
              </span>
            )}
          </span>
          {span !== "1x1" && <span className="min-w-0 truncate text-[12px] font-semibold">{failed ? "Send failed" : queue == null ? (running ? "syncfit" : "Off") : waiting ? `${waiting} waiting` : "Delivered"}</span>}
        </div>
      </WidgetCard>
      <Popover anchor={cardRef} open={open} onClose={() => setOpen(false)} width={320} testId="syncfit-flyout">
        <div className="mb-1 flex items-baseline justify-between px-1">
          <span className="font-semibold">syncfit</span>
          <span className="text-[11px] lb-muted">{status}</span>
        </div>
        {s?.found && (
          <div className="flex flex-col gap-0.5 px-1 text-[12px]">
            <div className="lb-muted">
              {running ? `Heartbeat ${ago(s.heartbeatAt, nowMs)}` : `Daemon not running (heartbeat ${ago(s.heartbeatAt, nowMs)})`}
              {s.peerConnected === false ? ", rec-dev not connected" : ""}
            </div>
            <div className="lb-muted">
              Queue: {queue == null ? "unknown" : `${queue.items} item${queue.items === 1 ? "" : "s"}, ${bytes(queue.bytes)}${queue.oldestAt ? `, oldest ${ago(queue.oldestAt, nowMs)}` : ""}`}
            </div>
            <div className="lb-muted">Last delivery receipt: {ago(s.lastReceiptAt, nowMs)}</div>
            {s.lastError && <div style={{ color: "var(--lb-red)" }}>Problem: {s.lastError.message}</div>}
            {shown && (
              <div className="mt-1">
                <div className="font-semibold">
                  Last send{shown.source ? ` from ${SOURCE[shown.source] ?? shown.source}` : ""}, {ago(shown.at, nowMs)}:{" "}
                  {sendPhase(shown, nowMs) === "sending"
                    ? `sending ${shown.files ?? ""} file${shown.files === 1 ? "" : "s"}`
                    : sendPhase(shown, nowMs) === "unfinished"
                      ? "did not finish"
                      : `${shown.queued} queued${shown.files != null ? ` of ${shown.files}` : ""}`}
                </div>
                {shown.error && <div style={{ color: "var(--lb-red)" }}>{shown.error}</div>}
                {refused.slice(0, 6).map((i) => (
                  <div key={i.path} className="truncate" title={i.path} style={{ color: "var(--lb-red)" }}>
                    {baseName(i.path)}: {i.reason ?? i.state}
                  </div>
                ))}
                {refused.length + (shown.itemsOmitted ?? 0) > 6 && <div className="lb-muted">and {refused.length - Math.min(6, refused.length) + (shown.itemsOmitted ?? 0)} more</div>}
              </div>
            )}
          </div>
        )}
        {!s?.found && <div className="px-2 py-2 text-[12px] lb-muted">syncfit's status file was not found on this PC.</div>}
        <button
          className="lb-row lb-focus mt-2 flex w-full items-center gap-2 rounded-lg border-none bg-transparent px-2 py-1.5 text-start text-[12.5px] font-semibold"
          disabled={preview || !s?.canSend}
          title={s?.canSend ? "Send the files you copied in Explorer (Ctrl+C)" : `Sending unavailable: ${s?.sendProblem ?? "syncfit not found"}`}
          onClick={() => send(null)}
        >
          <ClipboardPaste size={15} />
          Send copied files
        </button>
        <div className="px-2 text-[11px] lb-muted">Or drop files on this tile, or on the bar's « syncfit » button.</div>
        {note && (
          <div className="mt-1 px-2 text-[12px]" style={{ color: note.error ? "var(--lb-red)" : undefined }}>
            {note.text}
          </div>
        )}
      </Popover>
    </>
  );
}
