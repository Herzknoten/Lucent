// syncfit (Richard, 2026-12-09: « yes and both »): the send queue to rec-dev, shown from syncfit's own widget.json
// (pushed on change, no polling). The icon: accent while sending, a neutral count of files on their way (sent, rec-dev's
// receipt not in yet), amber when that receipt is late, red only when a send really failed (a non-zero exit, files
// refused), grey when the daemon is not running. No « queue » in anything shown (Richard, 2026-12-10: « queued » read
// as stuck behind another file).
// Drop files on the tile to send them; the flyout also sends the files copied in Explorer (paste).

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { ClipboardPaste, FolderCog, FolderSync } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { FlyoutPage } from "../lib/motion";
import { SyncFoldersView, editText } from "./SyncFolders";
import { useSyncthingEdits } from "../lib/syncthingEdits";
import { errorMessage, ipc } from "../lib/ipc";
import { useLocalState, useNow, usePreview } from "../lib/hooks";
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

const SOURCE: Record<string, string> = { explorer: "Explorer", lucent: "Herzbar", "drop-window": "drop window", cli: "the command line" };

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
  const [note, setNote] = useState<{ text: string; error: boolean } | null>(null);
  const [mine, setMine] = useState<SyncfitSend | null>(null);
  // The last failed send stays red until it is seen (the flyout opened).
  const [seenSeq, setSeenSeq] = useLocalState<number>("lucent.syncfit.seenSeq", 0);

  const running = syncfitRunning(s, nowMs);
  const phase = sendPhase(s?.lastSend, nowMs);
  // Red only for a real failure; a send whose process never reported back is « not confirmed », amber.
  const failed = phase !== "unfinished" && sendFailed(s, nowMs) && (s?.lastSend?.seq ?? 1) > seenSeq;
  const queue = s?.queue ?? null;
  const oldest = queue?.oldestAt ? Date.parse(queue.oldestAt) : NaN;
  const late = (queue?.items ?? 0) > 0 && ((Number.isFinite(oldest) && nowMs - oldest > CONFIRM_LATE_MS) || phase === "unfinished");

  useEffect(() => {
    if (open && s?.lastSend?.seq != null) setSeenSeq(s.lastSend.seq);
  }, [open, s?.lastSend?.seq, setSeenSeq]);

  const send = (paths: string[] | null) => {
    setNote({ text: "Handing to syncfit…", error: false });
    ipc.syncfitSend(paths).then(
      (r) => {
        setMine(r);
        const left = (r.files ?? r.items.length) - r.queued;
        setNote({ text: sendSummary(r, null), error: left > 0 || r.queued === 0 });
      },
      (e) => setNote({ text: `Could not send (${plainReason(errorMessage(e))})`, error: true }),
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

  const state = !s?.found ? "absent" : !running ? "off" : failed ? "failed" : queue?.sending || phase === "sending" ? "sending" : late ? "late" : "idle";
  const color =
    state === "failed" ? "var(--lb-red)" : state === "late" ? "var(--lb-amber)" : state === "sending" || dropping ? "var(--lb-accent)" : state === "idle" ? "var(--lb-text)" : "var(--lb-muted, #888)";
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
          : phase === "sending" || queue?.sending
            ? "Sending…"
            : failed && last
              ? sendSummary(last, s.lastReceiptAt)
              : late
                ? `Not confirmed yet: ${hint}`
                : waiting
                  ? `Sent, waiting for rec-dev: ${waiting} file${waiting === 1 ? "" : "s"} on the way`
                  : s.lastReceiptAt
                    ? `Received by rec-dev ✓ ${clockOf(s.lastReceiptAt)}`
                    : "Nothing on the way";
  const shown = mine && (!last || (mine.at ?? "") >= (last.at ?? "")) ? mine : last;
  const refused = shown?.items.filter((i) => i.state !== "queued") ?? [];

  return (
    <>
      <WidgetCard span={span} cardRef={cardRef} title={`syncfit: ${status}${holdText ? `\n${holdText}` : ""}`} onClick={() => setOpen((o) => !o)} className="cursor-pointer">
        <div className="relative flex h-full items-center justify-center gap-1.5" data-testid="syncfit" data-state={state} style={{ transform: dropping ? "scale(1.08)" : undefined, transition: "transform 160ms" }}>
          <span className="relative shrink-0">
            <FolderSync size={17} strokeWidth={2.2} className={state === "sending" ? "lb-stack-pulse" : undefined} style={{ color }}  />
            {span === "1x1" && (waiting > 0 || failed) && (
              <span
                className="absolute -end-2 -top-1.5 min-w-[14px] rounded-full px-1 text-center text-[9px] font-bold leading-[14px]"
                style={failed ? { background: "var(--lb-red)", color: "#fff" } : { background: "var(--lb-track)", color: late ? "var(--lb-amber)" : "var(--lb-text)" }}
                title={failed ? undefined : `${waiting} on the way`}
              >
                {failed ? "!" : waiting}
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
            <span className="min-w-0 truncate text-[12px] font-semibold" style={!failed && edits.length > 0 ? { color: editColor } : late && !failed ? { color: "var(--lb-amber)" } : undefined}>
              {failed ? "Not sent" : edits.length ? (edits.length === 1 ? short(edits[0]) : `${moving ? "⇅" : "✎"} ${edits.length} files`) : !running ? "Off" : phase === "sending" || queue?.sending ? "Sending…" : late ? "Not confirmed yet" : waiting ? `${waiting} on the way` : s?.lastReceiptAt ? "Received ✓" : "Ready"}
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
        }}
        width={folders ? 360 : 320}
        testId="syncfit-flyout"
      >
        <FlyoutPage id={folders ? "folders" : "main"}>
        {folders ? (
          <SyncFoldersView open={open} onBack={() => setFolders(false)} />
        ) : (
        <>
        <div className="mb-1 flex items-baseline justify-between px-1">
          <span className="font-semibold">syncfit</span>
          <span className="text-[11px] lb-muted">{status}</span>
        </div>
        {s?.found && (
          <div className="flex flex-col gap-0.5 px-1 text-[12px]">
            <div className="lb-muted">
              {s.stopping ? "syncfit is restarting" : running ? "syncfit is running" : `syncfit is not running (last seen ${ago(s.heartbeatAt, nowMs)})`}
              {s.peerConnected === false ? ", rec-dev is not connected" : ""}
            </div>
            <div className="lb-muted" style={late ? { color: "var(--lb-amber)" } : undefined}>
              On the way:{" "}
              {queue == null
                ? "unknown"
                : queue.items === 0
                  ? "nothing, all received"
                  : `${queue.items} file${queue.items === 1 ? "" : "s"}, ${bytes(queue.bytes)}${queue.oldestAt ? `, sent ${ago(queue.oldestAt, nowMs)}` : ""}. ${late ? `Not confirmed yet: ${hint}.` : "Syncing; waiting for rec-dev to confirm."}`}
            </div>
            <div className="lb-muted">Last received by rec-dev: {s.lastReceiptAt ? `${clockOf(s.lastReceiptAt)} (${ago(s.lastReceiptAt, nowMs)})` : "never"}</div>
            {s.lastError && (
              <div style={{ color: "var(--lb-red)" }} title={s.lastError.message}>
                Last problem: {/restart|stall|ceiling/i.test(s.lastError.message) ? "syncfit had to restart" : plainReason(s.lastError.message)}
                {s.lastError.at ? `, ${ago(s.lastError.at, nowMs)}` : ""}
              </div>
            )}
            {shown && (
              <div className="mt-1">
                <div className="font-semibold">
                  Last send{shown.source ? ` from ${SOURCE[shown.source] ?? shown.source}` : ""}, {ago(shown.at, nowMs)}:{" "}
                  {sendPhase(shown, nowMs) === "sending"
                    ? `sending ${shown.files ?? ""} file${shown.files === 1 ? "" : "s"}`
                    : sendPhase(shown, nowMs) === "unfinished"
                      ? "not confirmed yet"
                      : sendSummary(shown, s.lastReceiptAt)}
                </div>
                {shown.error && <div style={{ color: "var(--lb-red)" }} title={shown.error}>{plainReason(shown.error)}</div>}
                {refused.slice(0, 6).map((i) => (
                  <div key={i.path} className="truncate" title={i.path} style={{ color: "var(--lb-red)" }}>
                    <span title={i.reason ?? i.state}>{baseName(i.path)}: {plainReason(i.reason ?? i.state)}</span>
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
        <button
          className="lb-row lb-focus mt-1 flex w-full items-center gap-2 rounded-lg border-none bg-transparent px-2 py-1.5 text-start text-[12.5px] font-semibold"
          onClick={() => setFolders(true)}
          data-testid="sync-folders-open"
        >
          <FolderCog size={15} />
          Sync folders
          <span className="ms-auto text-[11px] font-normal lb-muted">pause, add, organize</span>
        </button>
        </>
        )}
        </FlyoutPage>
      </Popover>
    </>
  );
}
