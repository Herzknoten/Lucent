// Drop verbs (Richard, 2026-12-09): drag files onto the full bar and a row of verbs rises in the middle: keep on the
// Shelf, copy the paths, make a Todoist task, copy into the send-to folder, hand to syncfit, Taildrop to each set device. Drop on one to
// run it; anywhere else, the bar behaves as before (app icons still open the files, the Shelf tile still takes them).
// The folder and phone verbs show only once they are set in Settings.

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { ClipboardCopy, FolderInput, FolderSync, Inbox, ListTodo, Send, Smartphone } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { errorMessage, ipc, subscribe } from "../lib/ipc";
import { useNow, useSettings } from "../lib/hooks";
import { syncfitRunning, useSyncfit } from "../lib/syncfit";
import { plainError, sendNotes } from "../lib/syncfitWords";
import type { SyncfitSend } from "../types/lucent";

type VerbId = "shelf" | "path" | "todoist" | "folder" | "syncfit" | `taildrop:${string}`;

/** The Taildrop setting holds one or more device names, comma-separated (« iphone, rec-dev »). */
export function taildropDevices(setting: string | undefined): string[] {
  const out: string[] = [];
  for (const d of (setting ?? "").split(/[,; ]+/).map((x) => x.trim())) {
    if (/^[A-Za-z0-9][A-Za-z0-9.-]{0,62}$/.test(d) && !out.some((o) => o.toLowerCase() === d.toLowerCase())) out.push(d);
  }
  return out;
}

function baseName(p: string): string {
  return p.split(/[\\/]/).pop() || p;
}

function plural(n: number, one: string): string {
  return `${n} ${one}${n === 1 ? "" : "s"}`;
}

export function DropVerbs() {
  const providers = useSettings()?.providers;
  const folder = providers?.dropFolder?.trim() ?? "";
  const folderLabel = providers?.dropFolderLabel?.trim() || baseName(folder.replace(/[\\/]+$/, "")) || "folder";
  const devices = taildropDevices(providers?.taildropDevice);
  const syncfit = useSyncfit();
  const nowMs = useNow(60_000);
  const syncfitOn = !!syncfit?.canSend && syncfitRunning(syncfit, nowMs);
  const [dragging, setDragging] = useState(false);
  const [hover, setHover] = useState<VerbId | null>(null);
  // A link or selected text (not files): only « Task » makes sense, and a drop anywhere on the bar is one.
  const [textDrag, setTextDrag] = useState(false);
  const [note, setNote] = useState<{ text: string; error: boolean } | null>(null);
  const noteTimer = useRef<number | undefined>(undefined);

  const allVerbs: { id: VerbId; label: string; icon: React.ReactNode }[] = [
    { id: "shelf", label: "Shelf", icon: <Inbox size={15} /> },
    { id: "path", label: "Copy path", icon: <ClipboardCopy size={15} /> },
    { id: "todoist", label: "Task", icon: <ListTodo size={15} /> },
    ...(folder ? [{ id: "folder" as const, label: `To ${folderLabel}`, icon: <FolderInput size={15} /> }] : []),
    ...(syncfitOn ? [{ id: "syncfit" as const, label: "syncfit", icon: <FolderSync size={15} /> }] : []),
    ...devices.map((d) => ({ id: `taildrop:${d}` as const, label: `To ${d}`, icon: /phone|pad|pixel|galaxy/i.test(d) ? <Smartphone size={15} /> : <Send size={15} /> })),
  ];

  const verbs = textDrag ? allVerbs.filter((v) => v.id === "todoist") : allVerbs;

  useEffect(
    () =>
      subscribe("bar:text-drag", ({ phase, text }) => {
        if (phase === "enter" || phase === "over") {
          setTextDrag(true);
          setDragging(true);
          setHover("todoist");
          return;
        }
        setTextDrag(false);
        setDragging(false);
        setHover(null);
        if (phase === "drop" && text) {
          ipc.todoistQuickAdd(text).then(
            () => say("Task added to Todoist"),
            (e) => say(errorMessage(e), true),
          );
        }
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );

  const say = (text: string, error = false) => {
    setNote({ text, error });
    window.clearTimeout(noteTimer.current);
    noteTimer.current = window.setTimeout(() => setNote(null), error ? 5000 : 2500);
  };

  useEffect(() => () => window.clearTimeout(noteTimer.current), []);

  useEffect(() => {
    const verbAt = (p: { x: number; y: number }) =>
      (document.elementFromPoint(p.x / devicePixelRatio, p.y / devicePixelRatio)?.closest<HTMLElement>("[data-verb]")?.dataset.verb as VerbId | undefined) ?? null;
    const run = (verb: VerbId, paths: string[]) => {
      const n = paths.length;
      const done = (p: Promise<unknown>, text: (r: unknown) => string) => p.then((r) => say(text(r)), (e) => say(errorMessage(e), true));
      if (verb.startsWith("taildrop:")) {
        const device = verb.slice("taildrop:".length);
        say(`Sending to ${device}…`);
        return done(ipc.dropTaildrop(paths, device), (r) => `${plural(Number(r), "file")} sent to ${device}`);
      }
      switch (verb) {
        case "shelf":
          return done(ipc.shelfAdd(paths), () => `${plural(n, "item")} on the Shelf`);
        case "path":
          return done(ipc.dropCopyPaths(paths), () => (n === 1 ? "Path copied" : `${n} paths copied`));
        case "todoist": {
          const names = paths.map(baseName);
          const text = names.length === 1 ? `Review ${names[0]}` : `Review ${names[0]} and ${plural(names.length - 1, "more file")}`;
          return done(ipc.todoistQuickAdd(text), () => "Task added to Todoist");
        }
        case "folder":
          return done(ipc.dropSendFolder(paths), (r) => `${plural(Number(r), "file")} copied to ${folderLabel}`);
        case "syncfit":
          say("Handing to syncfit…");
          return done(ipc.syncfitSend(paths).catch((e) => Promise.reject(`Not sent: ${plainError(errorMessage(e))}`)), (r) => {
            const s = r as SyncfitSend;
            const saved = sendNotes(s, Date.now()).length;
            const left = (s.files ?? n) - s.queued;
            return `Sending ${plural(s.queued, "file")} to rec-dev${left > 0 ? `, ${left} not sent (see its tile)` : ""}${saved > 0 ? `, ${saved === s.queued ? "" : `${saved} `}as last saved` : ""}`;
          });
      }
    };
    const off = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type === "leave") {
        setDragging(false);
        setHover(null);
        return;
      }
      if (payload.type === "enter" || payload.type === "over") {
        setDragging(true);
        setHover(verbAt(payload.position));
        return;
      }
      // drop
      const verb = verbAt(payload.position);
      setDragging(false);
      setHover(null);
      if (verb && payload.paths.length > 0) void run(verb, payload.paths);
    });
    return () => void off.then((f) => f());
    // folderLabel / device only shape the messages; the listener reads them fresh on the next mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [folderLabel]);

  if (!dragging && !note) return null;
  return (
    <div className="lb-drop-verbs pointer-events-none absolute inset-0 flex items-center justify-center" data-testid="drop-verbs">
      {/* Dim and blur the bar behind the buttons while a drag is over it, like the flyouts (Richard, 2026-12-09). */}
      {dragging && <div aria-hidden className="lb-drop-scrim absolute inset-0" />}
      {dragging ? (
        <div className="lb-drop-row relative flex items-center gap-1.5">
          {verbs.map((v) => (
            <div key={v.id} data-verb={v.id} className="lb-drop-verb pointer-events-auto flex items-center gap-1.5 rounded-full px-3 py-1 text-[12px] font-semibold" data-hover={hover === v.id ? "" : undefined}>
              {v.icon}
              {v.label}
            </div>
          ))}
        </div>
      ) : (
        note && (
          <div className="lb-drop-note rounded-full px-3 py-1 text-[12px] font-semibold" data-error={note.error ? "" : undefined}>
            {note.text}
          </div>
        )
      )}
    </div>
  );
}
