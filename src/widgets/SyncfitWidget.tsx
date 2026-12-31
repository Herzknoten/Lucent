// syncfit (Richard, 2026-12-09: « yes and both »): the send queue to rec-dev, shown from syncfit's own widget.json
// (pushed on change, no polling). The icon: accent while sending, a neutral count of files on their way (sent, rec-dev's
// receipt not in yet), amber when that receipt is late, red only when a send really failed (a non-zero exit, files
// refused), grey when the daemon is not running. No « queue » in anything shown (Richard, 2026-12-10: « queued » read
// as stuck behind another file).
// Drop files on the tile to send them; the flyout also sends the files copied in Explorer (paste).

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { ArrowUp, Check, ChevronRight, ClipboardPaste, Clock, Copy, FolderCog, FolderSync, Play, Power, TriangleAlert, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { FlyoutPage } from "../lib/motion";
import { SyncFoldersView, editText } from "./SyncFolders";
import { useSyncthingEdits } from "../lib/syncthingEdits";
import { useHub } from "../engine/DataHub";
import { errorMessage, ipc } from "../lib/ipc";
import { useLocalState, useNow, usePreview, useTelemetryDemand } from "../lib/hooks";
import { NOT_RUNNING, syncHeadline, type SyncHeadline } from "../lib/health";
import { lookNow, useHealth, useShowsSync } from "../lib/syncHealth";
import { CONFIRM_LATE_MS, clockOf, conflictKey, conflictName, sendPhase, sendTrouble, syncfitRunning, useIsSyncfitTile, useSyncfit, type SendTrouble } from "../lib/syncfit";
import { newConflicts, seenAtFirst } from "../lib/syncConflicts";
import { plainError, sendNotes, upper } from "../lib/syncfitWords";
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

const files = (n: number) => `${n} file${n === 1 ? "" : "s"}`;

/** One send, by syncfit's own id. */
const sendKey = (x: SyncfitSend) => x.id ?? `${x.seq ?? ""}@${x.at ?? ""}`;

type State = "absent" | "off" | "failed" | "unsure" | "repair" | "sending" | "trouble" | "wait" | "late" | "moving" | "conflict" | "idle";
type Glance = { state: State; icon: typeof Check; color: string; title: string; detail: string; trouble?: SendTrouble; also?: string };

const SENT_BLUE = "var(--lb-accent)";
const REPAIR_TITLE = "SyncFit needs repair";

/** The one answer to « did my files arrive », for the tile and its flyout alike: a headline, one quiet line, and the
 *  files that did not go (Richard, 2026-12-22: « its too much info with same font and same space »). A failed send
 *  stays until it is dismissed or the next send. */
function glance(s: SyncfitStatus | null, shown: SyncfitSend | null, own: boolean, busy: boolean, dismissed: boolean, link: SyncHeadline | null, conflicts: number, nowMs: number): Glance {
  const grey = "var(--lb-muted, #888)";
  const amber = "var(--lb-amber)";
  const waiting = s?.queue?.items ?? 0;
  const away = s?.peerConnected === false;
  const running = syncfitRunning(s, nowMs);
  const phase = sendPhase(shown, nowMs);
  if (busy || phase === "sending") {
    const n = shown?.files || waiting;
    return { state: "sending", icon: ArrowUp, color: SENT_BLUE, title: !busy && n ? `Sending ${files(n)}` : "Sending…", detail: "" };
  }
  const repair = s?.repair === "needed";
  const trouble = dismissed ? null : sendTrouble(shown, nowMs);
  if (trouble) {
    const red = trouble.kind === "failed";
    return {
      state: red ? "failed" : "unsure",
      icon: TriangleAlert,
      color: red ? "var(--lb-red)" : amber,
      title: trouble.title,
      detail: [ago(trouble.at, nowMs), waiting ? `${waiting} on the way` : ""].filter(Boolean).join(" · "),
      trouble,
      also: [repair ? REPAIR_TITLE : s?.found && !running ? "syncfit is not running" : "", link?.warn ? link.title : ""].filter(Boolean).join(" · ") || undefined,
    };
  }
  // No Dismiss: it goes away once it is repaired.
  if (repair) return { state: "repair", icon: TriangleAlert, color: amber, title: REPAIR_TITLE, detail: `${link ? link.title : "Files are still syncing"}. Ask Claude on this laptop to run the repair.` };
  const off = (state: State, title: string, detail: string): Glance => ({ state, icon: Power, color: grey, title, detail });
  if (!s?.found) return off("absent", "syncfit is not installed", "Its status file was not found on this PC");
  if (!s.supported) return off("off", "Herzbar needs an update", "This syncfit is newer than Herzbar can read");
  const onWay = waiting ? `${files(waiting)} on the way` : "";
  if (s.repair === "installing") return off("off", "syncfit is being updated", onWay);
  // A planned exit; one that does not come back within its usual silence is « not running ».
  if (s.stopping && syncfitRunning({ ...s, stopping: false }, nowMs)) return off("off", "syncfit is restarting", onWay);
  if (!running) return off("off", "syncfit is not running", [onWay, s.heartbeatAt ? `Last seen ${ago(s.heartbeatAt, nowMs)}` : ""].filter(Boolean).join(" · "));
  const oldest = s.queue?.oldestAt ? Date.parse(s.queue.oldestAt) : NaN;
  const late = waiting > 0 && nowMs - oldest > CONFIRM_LATE_MS;
  // With Syncthing down « on the way » would not be true, so its own state comes first.
  if (link && (link.blocks || !s.queue?.sending))
    return {
      state: link.warn ? "trouble" : "wait",
      icon: link.warn ? TriangleAlert : Clock,
      color: link.warn ? amber : grey,
      title: link.title,
      detail: !waiting ? link.detail : link.blocks ? `${files(waiting)} waiting to go` : `${files(waiting)} ${late ? "not confirmed yet" : "on the way"} · ${link.detail}`,
    };
  if (s.queue?.sending) return { state: "sending", icon: ArrowUp, color: SENT_BLUE, title: waiting ? `Sending ${files(waiting)}` : "Sending…", detail: waiting ? bytes(s.queue.bytes) : "" };
  const sent = s.queue?.oldestAt ? `sent ${ago(s.queue.oldestAt, nowMs)}` : "";
  const gone = away ? "rec-dev is offline" : "";
  // Sent while open in its program: the words are in the flyout.
  const asSaved = sendNotes(shown, nowMs).length;
  const saved = asSaved > 0 && asSaved >= (shown?.queued ?? 0) && waiting <= asSaved ? "as last saved" : "";
  if (late) return { state: "late", icon: Clock, color: amber, title: `${files(waiting)} not confirmed yet`, detail: [gone, sent].filter(Boolean).join(" · ") };
  if (waiting) return { state: "moving", icon: ArrowUp, color: SENT_BLUE, title: onWay, detail: [saved, bytes(s.queue!.bytes), gone, sent].filter(Boolean).join(" · ") };
  // Sent from here a moment ago; syncfit's own count follows.
  if (own && shown && !(s.lastReceiptAt && s.lastReceiptAt >= (shown.finishedAt ?? shown.at ?? "")) && nowMs - Date.parse(shown.at ?? "") < 60_000)
    return { state: "moving", icon: ArrowUp, color: SENT_BLUE, title: `${files(shown.queued)} on the way`, detail: saved };
  if (conflicts) return { state: "conflict", icon: Copy, color: amber, title: `${conflicts} file conflict${conflicts === 1 ? "" : "s"}`, detail: "Changed in two places, so both copies were kept" };
  if (away) return { state: "idle", icon: Clock, color: grey, title: "rec-dev is offline", detail: "Files you send go out when it is back" };
  if (s.lastReceiptAt) return { state: "idle", icon: Check, color: "var(--lb-green)", title: "Everything arrived", detail: `Last file ${ago(s.lastReceiptAt, nowMs)}` };
  return { state: "idle", icon: Check, color: grey, title: "Ready to send", detail: "" };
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
  const running = syncfitRunning(s, nowMs);
  const [dismissedId, setDismissedId] = useLocalState<string>("lucent.syncfit.dismissed", "");
  const isDismissed = (x: SyncfitSend | null) => !!x && (sendKey(x) === dismissedId || (x.id != null && !!s?.dismissed?.includes(x.id)) || (x.seq != null && x.seq <= seenSeq));

  const send = (paths: string[] | null) => {
    setBusy(true);
    setProblem(null);
    ipc
      .syncfitSend(paths)
      .then(setMine, (e) => {
        // A send that ran and was refused is in last-send.json, with its files: that says more than this.
        const message = errorMessage(e);
        if (!message.startsWith("syncfit: ")) setProblem(upper(plainError(message)));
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
  useIsSyncfitTile(!preview);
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

  // Conflicts he dismissed stay away for good (two old ones from the Dell are there from the first day).
  const [conflictsGone, setConflictsGone] = useLocalState<string[]>("lucent.syncfit.conflictsGone", [], true);
  const conflicts = (s?.conflicts?.items ?? []).filter((c) => !conflictsGone.includes(conflictKey(c)));
  const unlisted = Math.max(0, (s?.conflicts?.count ?? 0) - (s?.conflicts?.items.length ?? 0));
  // Only a new one colours the tile: seen once in the flyout, or old, it is just listed there.
  const [conflictsSeen, setConflictsSeen] = useLocalState<string[] | null>("lucent.syncfit.conflictsSeen", null, true);
  const news = newConflicts(conflicts, conflictsSeen, nowMs).length;
  // The first whole look: what comes after it is new.
  const firstLook = !preview && conflictsSeen === null && s?.conflicts?.complete ? s.conflicts.items : null;
  useEffect(() => {
    if (firstLook) setConflictsSeen(seenAtFirst(firstLook));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [firstLook]);
  const seenNow = useRef<string[]>([]);
  seenNow.current = news ? conflicts.map(conflictKey) : [];
  useEffect(() => {
    if (!open) return;
    // Once it closes, however it is closed: the headline stays what it was while he reads it.
    return () => {
      if (seenNow.current.length > 0) setConflictsSeen(seenNow.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);
  const [conflictNote, setConflictNote] = useState<string | null>(null);
  const last = s?.lastSend ?? null;
  const shown = mine && (!last || (mine.at ?? "") >= (last.at ?? "")) ? mine : last;
  const g: Glance =
    problem != null && !busy
      ? { state: "failed", icon: TriangleAlert, color: "var(--lb-red)", title: "Not sent", detail: problem }
      : glance(s, shown, shown === mine, busy, isDismissed(shown), link, news && conflicts.length + unlisted, nowMs);
  const state = g.state;
  const failed = state === "failed";
  const alarm = failed || state === "unsure" || state === "repair" || state === "trouble" || state === "conflict";
  const amber = !failed && (alarm || state === "late");
  const color = dropping && !failed ? "var(--lb-accent)" : state === "idle" || state === "moving" ? "var(--lb-text)" : g.color;
  const waiting = s?.queue?.items ?? 0;

  // syncfit's own icon keeps quiet once he could see it here (the bar is up, the tile is red); a new failure gets one
  // popup, from here. Behind a fullscreen app or an auto-hidden bar nothing is noted, so that icon can still warn.
  const barHidden = useHub((h) => h.fullscreen);
  const troubleId = g.trouble ? (shown?.id ?? null) : null;
  useEffect(() => {
    if (preview || barHidden || !troubleId || !g.trouble) return;
    const t = g.trouble;
    // A moment first: a page that just started does not know yet whether the bar is hidden.
    const timer = window.setTimeout(() => ipc.syncfitSeen({ shown: troubleId }).then(
      (news) => {
        if (!news || open || !t.at || Date.now() - Date.parse(t.at) > 10 * 60_000) return;
        void ipc.pushToast({
          id: `syncfit-${troubleId}`,
          kind: "system",
          title: t.name ? `${t.kind === "failed" ? "Not sent" : "Check"}: ${t.name}` : t.title,
          subtitle: upper(t.items.length === 1 ? t.items[0].why : (t.note ?? "Click the syncfit tile to see which files")),
          actionLabel: "Dismiss",
          action: { kind: "syncfit-dismiss", id: troubleId },
          durationMs: 10_000,
        });
      },
      () => undefined,
    ), 1500);
    return () => window.clearTimeout(timer);
    // Once per send and each time the bar comes back.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [preview, barHidden, troubleId]);
  const repairSeen = !preview && !barHidden && s?.repair === "needed";
  useEffect(() => {
    if (!repairSeen) return;
    const note = () => void ipc.syncfitSeen({ repair: true }).catch(() => undefined);
    const first = window.setTimeout(note, 1500);
    const timer = window.setInterval(note, 5 * 60_000);
    return () => {
      window.clearTimeout(first);
      window.clearInterval(timer);
    };
  }, [repairSeen]);
  const dismiss = () => {
    if (problem != null) return setProblem(null);
    if (!shown) return;
    setDismissedId(sendKey(shown));
    if (shown.id) void ipc.syncfitSeen({ dismissed: shown.id }).catch(() => undefined);
  };

  // « Sync my edits »: a badge while a deck is open or its edits are going out (Richard, 2026-12-10: « how od i know
  // its waiting and syccing later »).
  const edits = useSyncthingEdits();
  const holdText = edits.map((e) => `${editText(e)} (${e.label})`).join("\n");
  const moving = edits.some((e) => e.phase === "syncing" || e.phase === "saving");
  const editColor = moving ? "var(--lb-accent)" : "var(--lb-amber)";
  const short = (e: (typeof edits)[number]) =>
    e.phase === "syncing" ? `⇅ Syncing ${e.file}…` : e.phase === "saving" ? `⇅ OneDrive saving ${e.file}…` : e.phase === "closed" ? `✎ Waiting on ${e.file}` : `✎ Editing ${e.file}`;
  const list = g.trouble?.items ?? [];
  const notes = busy ? [] : sendNotes(shown, nowMs);
  // One reason for all of them is said once, under the names.
  const reasons = [...new Set(list.map((i) => i.why))];
  const said = [reasons.length === 1 ? reasons[0] : null, g.trouble?.note].filter((x): x is string => !!x);
  const hidden = Math.max(0, list.length - 4) + (g.trouble?.more ?? 0);
  // syncfit's own trouble, unless it recovered (a restart that is over, or files that arrived since).
  const trouble = running && s?.lastError && !/restart|stall|ceiling/i.test(s.lastError.message) && (s.lastError.at ?? "") > (s.lastReceiptAt ?? "") ? s.lastError : null;

  return (
    <>
      <WidgetCard span={span} cardRef={cardRef} title={`syncfit: ${g.title}${g.detail ? `, ${g.detail}` : ""}${holdText ? `\n${holdText}` : ""}`} onClick={() => setOpen((o) => !o)} className="cursor-pointer">
        <div className="relative flex h-full items-center justify-center gap-1.5" data-testid="syncfit" data-state={state} style={{ transform: dropping ? "scale(1.08)" : undefined, transition: "transform 160ms" }}>
          <span className="relative shrink-0">
            <FolderSync size={17} strokeWidth={2.2} className={state === "sending" ? "lb-stack-pulse" : undefined} style={{ color }}  />
            {span === "1x1" && (waiting > 0 || alarm) && (
              <span
                className="absolute -end-2 -top-1.5 min-w-[14px] rounded-full px-1 text-center text-[9px] font-bold leading-[14px]"
                style={failed ? { background: "var(--lb-red)", color: "#fff" } : { background: "var(--lb-track)", color: amber ? "var(--lb-amber)" : "var(--lb-text)" }}
                title={alarm ? undefined : `${waiting} on the way`}
              >
                {alarm ? "!" : waiting}
              </span>
            )}
          </span>
          {span === "1x1" && edits.length > 0 && !alarm && (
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
            // As wide as its words up to a limit: a long file name must not push the clock around.
            <span className="flex min-w-0 max-w-[150px] flex-col leading-tight">
            <span className="truncate text-[12px] font-semibold" style={!alarm && edits.length > 0 ? { color: editColor } : amber ? { color: "var(--lb-amber)" } : undefined}>
              {failed ? "Not sent" : alarm ? g.title : edits.length ? (edits.length === 1 ? short(edits[0]) : `${moving ? "⇅" : "✎"} ${edits.length} files`) : state === "off" ? "Off" : state === "idle" && s?.peerConnected !== false ? (s?.lastReceiptAt ? "Received ✓" : "Ready") : g.title}
            </span>
            {g.detail && (alarm || edits.length === 0) && <span className="truncate text-[11px] lb-muted">{g.detail}</span>}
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
          setConflictNote(null);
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
            <g.icon size={18} strokeWidth={2.4} className={state === "sending" ? "lb-stack-pulse" : undefined} />
          </span>
          <div className="min-w-0 flex-1">
            <div className="truncate text-[14px] font-semibold leading-[19px]">{g.title}</div>
            {g.detail && <div className="line-clamp-3 text-[11.5px] leading-[16px] lb-muted" title={g.detail}>{g.detail}</div>}
          </div>
        </div>
        {(list.length > 0 || said.length > 0) && (
          <div className="mx-1.5 mb-3 flex flex-col gap-2 rounded-lg px-3 py-2.5" style={{ background: "var(--lb-card)" }} data-testid="syncfit-refused">
            {list.slice(0, 4).map((i) => (
              <div key={i.path} className="min-w-0" title={`${i.path}\n${i.raw}`}>
                <div className="truncate text-[12px] leading-[16px]">{i.name}</div>
                {reasons.length > 1 && <div className="text-[10.5px] leading-[14px] lb-muted">{upper(i.why)}</div>}
              </div>
            ))}
            {hidden > 0 && <div className="text-[10.5px] lb-muted">and {hidden} more</div>}
            {said.map((x) => (
              <div key={x} className="text-[10.5px] leading-[14px] lb-muted">{upper(x)}</div>
            ))}
          </div>
        )}
        {notes.length > 0 && (
          <div className="mx-1.5 mb-3 flex flex-col gap-2 rounded-lg px-3 py-2.5" style={{ background: "var(--lb-card)" }} data-testid="syncfit-notes">
            {notes.slice(0, 4).map((i) => (
              <div key={i.path} className="min-w-0" title={i.path}>
                <div className="truncate text-[12px] leading-[16px]">{i.name}</div>
                <div className="break-words text-[10.5px] leading-[14px] lb-muted">{upper(i.note)}</div>
              </div>
            ))}
            {notes.length > 4 && <div className="text-[10.5px] lb-muted">and {notes.length - 4} more</div>}
          </div>
        )}
        {conflicts.length > 0 && (
          <div className="mx-1.5 mb-3 rounded-lg px-1.5 py-1.5" style={{ background: "var(--lb-card)" }} data-testid="syncfit-conflicts">
            {state !== "conflict" && <div className="px-1.5 pb-1 pt-0.5 text-[10.5px] lb-muted" style={news ? { color: "var(--lb-amber)" } : undefined}>{conflicts.length + unlisted} file conflict{conflicts.length + unlisted === 1 ? "" : "s"}, both copies kept</div>}
            {conflicts.slice(0, 5).map((c) => {
              const { name, day } = conflictName(c.path);
              return (
                <div key={conflictKey(c)} className="flex items-center gap-1">
                  <button
                    className="lb-row lb-focus min-w-0 flex-1 rounded-md border-none bg-transparent px-1.5 py-1 text-start"
                    title={`Show in Explorer: ${c.path}`}
                    onClick={() => ipc.syncfitConflictShow(c.folder, c.path).then(() => setConflictNote(null), (e) => setConflictNote(errorMessage(e)))}
                  >
                    <div className="truncate text-[12px] leading-[16px]">{name}</div>
                    <div className="truncate text-[10.5px] leading-[14px] lb-muted">{[c.folder, day && `other copy from ${day}`].filter(Boolean).join(" · ")}</div>
                  </button>
                  <button className="lb-icon-btn lb-focus h-6 w-6 shrink-0" aria-label={`Dismiss ${name}`} title="Dismiss for good (both copies stay)" onClick={() => setConflictsGone((l) => [...l, conflictKey(c)])}>
                    <X size={13} />
                  </button>
                </div>
              );
            })}
            {conflicts.length + unlisted > 5 && <div className="px-1.5 py-0.5 text-[10.5px] lb-muted">and {Math.max(0, conflicts.length - 5) + unlisted} more</div>}
            {conflictNote && <div className="px-1.5 py-0.5 text-[10.5px]" style={{ color: "var(--lb-red)" }}>{conflictNote}</div>}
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
          {(failed || state === "unsure") && (
            <button
              className="lb-row lb-focus flex w-full items-center gap-2.5 rounded-lg border-none bg-transparent px-2 py-2 text-start text-[12px]"
              onClick={dismiss}
              data-testid="syncfit-dismiss"
            >
              <X size={15} className="shrink-0" />
              {conflicts.length ? "Dismiss the failed send" : "Dismiss"}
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
            title={s?.canSend ? "Sends the files you copied in Explorer (Ctrl+C). You can also drop files on the syncfit tile." : s?.found ? "Sending is not possible right now: syncfit is starting, or needs repair" : "syncfit is not installed"}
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
