/**
 * « Sticky notes » (build 111): every note in the bar's popover as a colored card, editable in place. Each card can go
 * on the desktop (its own small window, optionally always on top) and come back. See `stickies.rs`.
 */
import { ArrowUpRight, ExternalLink, Pin, Plus, Star, StickyNote, Trash2, Undo2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { ColorDots, NoteText, STICKY_COLORS, newId, useStickies, type NoteActions } from "../components/stickies";
import { useProvider } from "../lib/hooks";
import { useI18n } from "../i18n";
import { ipc, type Sticky } from "../lib/ipc";
import type { CalendarData, WidgetProps } from "../types/lucent";

function firstLine(text: string): string {
  return text.split("\n").find((l) => l.trim())?.trim() ?? "";
}

/** The meeting on right now (or starting within 10 minutes), by its calendar title. */
function currentMeeting(events: CalendarData["events"] | undefined, nowMs: number): string {
  const e = (events ?? []).find((ev) => !ev.allDay && Date.parse(ev.start) - nowMs < 10 * 60_000 && Date.parse(ev.end) > nowMs);
  return e?.title?.trim() ?? "";
}

function SendLine({ actions }: { actions: React.MutableRefObject<NoteActions | null> }) {
  const [state, setState] = useState<"" | "sent" | "empty" | "failed">("");
  const title = state === "sent" ? "Sent to Tasks" : state === "empty" ? "Put the cursor on a line with text first" : state === "failed" ? "Todoist did not take it" : "Send the line the cursor is on to Tasks";
  return (
    <button
      className="lb-sticky-btn"
      data-testid="sticky-send"
      title={title}
      aria-label="Send line to Tasks"
      style={state === "failed" || state === "empty" ? { color: "#d13438" } : state === "sent" ? { color: "#1a7f37" } : undefined}
      // Keeps the caret where it is in the note.
      onMouseDown={(e) => e.preventDefault()}
      onClick={() =>
        void actions.current?.sendLine().then((r) => {
          setState(r);
          window.setTimeout(() => setState(""), 2500);
        })
      }
    >
      <ArrowUpRight size={13} />
    </button>
  );
}

function NoteCard({ note, focus, onDelete, here }: { note: Sticky; focus: boolean; onDelete: (n: Sticky) => void; here: boolean }) {
  const { t } = useI18n();
  const actions = useRef<NoteActions | null>(null);
  const c = STICKY_COLORS[note.color] ?? STICKY_COLORS.yellow;
  const act = (p: Promise<unknown>) => void p.catch(() => undefined);
  return (
    <div data-testid="sticky-card" className="lb-sticky-card flex flex-col overflow-hidden rounded-[10px]" style={{ background: c.page, color: c.ink }}>
      <div className="flex h-7 items-center gap-1 px-1.5" style={{ background: c.strip }}>
        <ColorDots value={note.color} label={t("sticky.color")} onPick={(color) => act(ipc.stickySave({ ...note, color, updated: note.updated }))} />
        {note.context ? (
          <span className="min-w-0 flex-1 truncate ps-1 text-[10.5px]" style={{ opacity: here ? 0.95 : 0.6, fontWeight: here ? 600 : 400 }} title={`Made during « ${note.context} »`}>
            {note.context}
          </span>
        ) : (
          <span className="flex-1" />
        )}
        <SendLine actions={actions} />
        <button className="lb-sticky-btn" title={note.pinned ? "Unpin" : "Pin to the top"} aria-label="Pin" aria-pressed={!!note.pinned} onClick={() => act(ipc.stickySetPinned(note.id, !note.pinned))}>
          <Star size={13} fill={note.pinned ? "currentColor" : "none"} style={{ opacity: note.pinned ? 1 : 0.45 }} />
        </button>
        {note.out && (
          <button className="lb-sticky-btn" title={t("sticky.onTop")} aria-label={t("sticky.onTop")} aria-pressed={note.onTop} onClick={() => act(ipc.stickySetOnTop(note.id, !note.onTop))}>
            <Pin size={13} style={{ opacity: note.onTop ? 1 : 0.45 }} />
          </button>
        )}
        <button
          data-testid="sticky-out"
          className="lb-sticky-btn"
          title={note.out ? t("sticky.popIn") : t("sticky.popOut")}
          aria-label={note.out ? t("sticky.popIn") : t("sticky.popOut")}
          onClick={() => act(ipc.stickySetOut(note.id, !note.out))}
        >
          {note.out ? <Undo2 size={13} /> : <ExternalLink size={13} />}
        </button>
        <button
          className="lb-sticky-btn"
          title={t("sticky.delete")}
          aria-label={t("sticky.delete")}
          data-testid="sticky-delete"
          onClick={() => onDelete(note)}
        >
          <Trash2 size={13} />
        </button>
      </div>
      <NoteText
        note={note}
        autoFocus={focus}
        actions={actions}
        placeholder={t("sticky.placeholder")}
        className="lb-sticky-text h-[92px] w-full resize-none border-none bg-transparent px-2.5 py-2 text-[12.5px] leading-snug outline-none"
        style={{ color: c.ink }}
      />
    </div>
  );
}

export function StickyNotesWidget({ instance, span, preview }: WidgetProps) {
  const { t } = useI18n();
  const ref = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [notes, setNotes] = useStickies(!preview);
  const [fresh, setFresh] = useState<string | null>(null);
  // Build 141: one click deletes at once (it took a second click to confirm, which read as a delay); Undo for 6 s.
  const [undo, setUndo] = useState<Sticky | null>(null);
  const undoTimer = useRef<number | undefined>(undefined);
  const remove = (n: Sticky) => {
    setNotes((notes ?? []).filter((x) => x.id !== n.id));
    void ipc.stickyDelete(n.id).catch(() => undefined);
    if (n.text.trim()) {
      setUndo(n);
      window.clearTimeout(undoTimer.current);
      undoTimer.current = window.setTimeout(() => setUndo(null), 6000);
    }
  };
  const restore = () => {
    if (!undo) return;
    window.clearTimeout(undoTimer.current);
    // Out of « Recently deleted », under a new id: a late save of the old editor cannot bring back a second copy.
    void ipc.stickyUntrash(undo.id).catch(() => undefined);
    setUndo(null);
  };
  const calendar = useProvider<CalendarData>("calendar");
  const meeting = preview ? "" : currentMeeting(calendar.data?.events, Date.now());
  const [query, setQuery] = useState("");
  const [trash, setTrash] = useState<{ note: Sticky; deletedAt: number }[]>([]);
  const [showTrash, setShowTrash] = useState(false);
  // Notes of the meeting that is on now first, then pinned, then newest created; stable while typing (an edit never
  // moves a card under the cursor).
  const rank = (n: Sticky) => (meeting && n.context === meeting ? 0 : n.pinned ? 1 : 2);
  const all = [...(notes ?? [])].sort((a, b) => rank(a) - rank(b) || b.id.localeCompare(a.id));
  const q = query.trim().toLowerCase();
  const list = q ? all.filter((n) => n.text.toLowerCase().includes(q) || (n.context ?? "").toLowerCase().includes(q)) : all;
  const top = all[0];
  useEffect(() => {
    if (!open) return;
    void ipc.stickyTrash().then(setTrash).catch(() => undefined);
  }, [open, notes]);

  const add = () => {
    const note: Sticky = { id: newId(), text: "", color: top?.color ?? "yellow", out: false, onTop: false, bounds: null, updated: Date.now(), context: meeting };
    setQuery("");
    setFresh(note.id);
    void ipc.stickySave(note).catch(() => undefined);
  };

  // Grown by itself it stays the icon while there is nothing to read (lib/barFit.ts measures it as it is).
  const icon = span === "1x1" || (!preview && !instance.always && instance.span === "1x1" && all.length === 0);

  return (
    <>
      {/* Width (build 126; Richard: « the width of it is wrongly built »): 1x1 is the icon alone, as narrow as the
          other icon tiles (it was a full unit with the icon stuck at its left); 2x1 is as wide as its text, capped. */}
      <WidgetCard cardRef={ref} span={icon ? "1x1" : span} fit={icon ? "icon" : undefined} hug={!icon} onClick={() => !preview && setOpen((o) => !o)} title={t("widget.sticky.name")}>
        <div className={icon ? "flex h-full w-full items-center justify-center" : "flex min-w-0 max-w-[200px] items-center gap-2"} data-testid="sticky-widget">
          <StickyNote size={16} className="shrink-0" style={{ color: top ? STICKY_COLORS[top.color]?.strip : "var(--lb-amber)" }} />
          {!icon && (
            <div className="min-w-0 flex-1 leading-tight">
              <div className="truncate font-semibold">{all.length > 1 && !preview ? t("sticky.count", { n: String(all.length) }) : t("widget.sticky.name")}</div>
              <div className="truncate lb-muted" style={{ fontSize: "var(--lb-small)" }}>
                {preview ? t("notes.sample") : top ? firstLine(top.text) || t("sticky.count", { n: String(list.length) }) : t("sticky.empty")}
              </div>
            </div>
          )}
        </div>
      </WidgetCard>
      <Popover anchor={ref} open={open} onClose={() => (setOpen(false), setFresh(null))} width={360} testId="sticky-popover">
        <div className="mb-2 flex items-center gap-2 px-0.5">
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="text-[13px] font-semibold leading-tight">{t("widget.sticky.name")}</span>
            {all.length > 0 && <span className="text-[10.5px] leading-tight lb-muted">{t("sticky.count", { n: String(all.length) })}</span>}
          </span>
          {all.some((n) => n.out) && (
            <>
              <button data-testid="sticky-show-all" className="lb-ghost lb-focus" title="Bring every note on the desktop to the front" onClick={() => void ipc.stickyShowAll().catch(() => undefined)}>
                Show all
              </button>
              <button data-testid="sticky-stack" className="lb-ghost lb-focus" title="Line the desktop notes up along the right edge of the main screen" onClick={() => void ipc.stickyStack().catch(() => undefined)}>
                Stack
              </button>
            </>
          )}
          <button data-testid="sticky-add" className="lb-ghost lb-focus" data-tone="accent" title="New note (Win+Alt+N puts one on the desktop; Ctrl+D in a note makes a checklist line)" onClick={add}>
            <Plus size={13} />
            {t("sticky.new")}
          </button>
        </div>
        {undo && (
          <div className="mb-2 flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-[11.5px]" style={{ background: "var(--lb-card)" }} data-testid="sticky-undo">
            <span className="min-w-0 flex-1 truncate lb-muted">Deleted « {firstLine(undo.text).slice(0, 40)} »</span>
            <button className="lb-ghost lb-focus" data-tone="accent" onClick={restore}>
              Undo
            </button>
          </div>
        )}
        {(all.length > 5 || q) && (
          <input
            data-testid="sticky-search"
            className="lb-focus mb-2 w-full rounded-lg border-none px-2.5 py-1.5 text-[12px] outline-none"
            style={{ background: "var(--lb-card)", color: "var(--lb-text)" }}
            placeholder="Search notes"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        )}
        {notes && list.length === 0 && <div className="px-1 py-5 text-center text-[11.5px] lb-muted">{q ? "No note matches" : t("sticky.empty")}</div>}
        <div className="flex max-h-[440px] flex-col gap-2 overflow-y-auto pe-0.5">
          {list.map((n) => (
            <NoteCard key={n.id} note={n} focus={n.id === fresh} onDelete={remove} here={!!meeting && n.context === meeting} />
          ))}
        </div>
        {trash.length > 0 && (
          <div className="mt-2 px-0.5">
            <button className="lb-ghost lb-focus" data-testid="sticky-trash-toggle" aria-expanded={showTrash} onClick={() => setShowTrash(!showTrash)}>
              Recently deleted ({trash.length})
            </button>
            {showTrash && (
              <div className="mt-1 flex max-h-[150px] flex-col gap-0.5 overflow-y-auto">
                {trash.map((d) => (
                  <div key={d.note.id + d.deletedAt} className="lb-row flex items-center gap-2 rounded-lg px-2 py-1 text-[11.5px]">
                    <span className="min-w-0 flex-1 truncate">{firstLine(d.note.text)}</span>
                    <span className="shrink-0 lb-muted">{Math.max(1, 7 - Math.floor((Date.now() - d.deletedAt) / 86_400_000))} d left</span>
                    <button className="lb-ghost lb-focus" onClick={() => void ipc.stickyUntrash(d.note.id).catch(() => undefined)}>
                      Restore
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </Popover>
    </>
  );
}
