/**
 * « Sticky notes » (build 111): every note in the bar's popover as a colored card, editable in place. Each card can go
 * on the desktop (its own small window, optionally always on top) and come back. See `stickies.rs`.
 */
import { ExternalLink, Pin, Plus, StickyNote, Trash2, Undo2 } from "lucide-react";
import { useRef, useState } from "react";
import { Popover, WidgetCard } from "../components/ui";
import { ColorDots, NoteText, STICKY_COLORS, newId, useStickies } from "../components/stickies";
import { useI18n } from "../i18n";
import { ipc, type Sticky } from "../lib/ipc";
import type { WidgetProps } from "../types/lucent";

function firstLine(text: string): string {
  return text.split("\n").find((l) => l.trim())?.trim() ?? "";
}

function NoteCard({ note, focus, onDelete }: { note: Sticky; focus: boolean; onDelete: (n: Sticky) => void }) {
  const { t } = useI18n();
  const c = STICKY_COLORS[note.color] ?? STICKY_COLORS.yellow;
  const act = (p: Promise<unknown>) => void p.catch(() => undefined);
  return (
    <div data-testid="sticky-card" className="lb-sticky-card flex flex-col overflow-hidden rounded-[10px]" style={{ background: c.page, color: c.ink }}>
      <div className="flex h-7 items-center gap-1 px-1.5" style={{ background: c.strip }}>
        <ColorDots value={note.color} label={t("sticky.color")} onPick={(color) => act(ipc.stickySave({ ...note, color, updated: note.updated }))} />
        <span className="flex-1" />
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
        placeholder={t("sticky.placeholder")}
        className="lb-sticky-text h-[92px] w-full resize-none border-none bg-transparent px-2.5 py-2 text-[12.5px] leading-snug outline-none"
        style={{ color: c.ink }}
      />
    </div>
  );
}

export function StickyNotesWidget({ span, preview }: WidgetProps) {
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
    // A new id: the old one stays deleted, so a late save of the old editor cannot bring back a second copy.
    void ipc.stickySave({ ...undo, id: newId(), out: false, updated: Date.now() }).catch(() => undefined);
    setUndo(null);
  };
  // Newest created first, stable while typing (an edit never moves a card under the cursor).
  const list = [...(notes ?? [])].sort((a, b) => b.id.localeCompare(a.id));
  const top = list[0];

  const add = () => {
    const note: Sticky = { id: newId(), text: "", color: top?.color ?? "yellow", out: false, onTop: false, bounds: null, updated: Date.now() };
    setFresh(note.id);
    void ipc.stickySave(note).catch(() => undefined);
  };

  return (
    <>
      {/* Width (build 126; Richard: « the width of it is wrongly built »): 1x1 is the icon alone, as narrow as the
          other icon tiles (it was a full unit with the icon stuck at its left); 2x1 is as wide as its text, capped. */}
      <WidgetCard span={span} cardRef={ref} fit={span === "1x1" ? "icon" : undefined} hug={span !== "1x1"} onClick={() => !preview && setOpen((o) => !o)} title={t("widget.sticky.name")}>
        <div className={span === "1x1" ? "flex h-full w-full items-center justify-center" : "flex min-w-0 max-w-[200px] items-center gap-2"} data-testid="sticky-widget">
          <StickyNote size={17} className="shrink-0" style={{ color: top ? STICKY_COLORS[top.color]?.strip : "var(--lb-amber)" }} />
          {span !== "1x1" && (
            <div className="min-w-0 flex-1 leading-tight">
              <div className="truncate font-semibold">{t("widget.sticky.name")}</div>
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
            {list.length > 0 && <span className="text-[10.5px] leading-tight lb-muted">{t("sticky.count", { n: String(list.length) })}</span>}
          </span>
          {list.some((n) => n.out) && (
            <button data-testid="sticky-show-all" className="lb-ghost lb-focus" title="Bring every note on the desktop to the front" onClick={() => void ipc.stickyShowAll().catch(() => undefined)}>
              Show all
            </button>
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
        {notes && list.length === 0 && <div className="px-1 py-5 text-center text-[11.5px] lb-muted">{t("sticky.empty")}</div>}
        <div className="flex max-h-[440px] flex-col gap-2 overflow-y-auto pe-0.5">
          {list.map((n) => (
            <NoteCard key={n.id} note={n} focus={n.id === fresh} onDelete={remove} />
          ))}
        </div>
      </Popover>
    </>
  );
}
