/**
 * One sticky note on the desktop (`?window=sticky&id=…`, build 111). A thin colored strip to drag it by, with new
 * note, keep on top, color, back to the bar; the rest is the text. No data hub, no polling: the note arrives from
 * `sticky_list` and `stickies:changed`. Closing (×, Alt+F4) puts it back in the bar only.
 */
import { Palette, Pin, Plus, Trash2, X } from "lucide-react";
import { useState } from "react";
import { useI18n } from "../i18n";
import { ipc, type Sticky } from "../lib/ipc";
import { ColorDots, NoteText, STICKY_COLORS, newId, useStickies } from "./stickies";

export function StickyWindow() {
  const { t } = useI18n();
  const id = new URLSearchParams(window.location.search).get("id") ?? "";
  const [notes] = useStickies();
  const note = notes?.find((n) => n.id === id);
  const [colors, setColors] = useState(false);

  // Deleted from the bar while open here: the backend closes the window; nothing to show meanwhile.
  if (!note) return <div className="h-screen w-screen" style={{ background: STICKY_COLORS.yellow.page }} />;
  const c = STICKY_COLORS[note.color] ?? STICKY_COLORS.yellow;
  const act = (p: Promise<unknown>) => void p.catch(() => undefined);
  const another = () => {
    const n: Sticky = { id: newId(), text: "", color: note.color, out: false, onTop: note.onTop, bounds: null, updated: Date.now() };
    void ipc
      .stickySave(n)
      .then(() => ipc.stickySetOut(n.id, true))
      .catch(() => undefined);
  };

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden" style={{ background: c.page, color: c.ink }} data-testid="sticky-window">
      <div data-tauri-drag-region className="flex h-8 shrink-0 select-none items-center gap-0.5 px-1" style={{ background: c.strip }}>
        <button className="lb-sticky-btn" title={t("sticky.new")} aria-label={t("sticky.new")} onClick={another}>
          <Plus size={14} />
        </button>
        <span data-tauri-drag-region className="h-full flex-1" />
        <button className="lb-sticky-btn" title={t("sticky.onTop")} aria-label={t("sticky.onTop")} aria-pressed={note.onTop} onClick={() => act(ipc.stickySetOnTop(note.id, !note.onTop))}>
          <Pin size={13} style={{ opacity: note.onTop ? 1 : 0.4, transform: note.onTop ? undefined : "rotate(45deg)" }} />
        </button>
        <button className="lb-sticky-btn" title={t("sticky.color")} aria-label={t("sticky.color")} aria-expanded={colors} onClick={() => setColors(!colors)}>
          <Palette size={13} />
        </button>
        {/* Build 142: delete from here too. It stays 7 days under « Recently deleted » in the bar's notes panel. */}
        <button className="lb-sticky-btn" title={`${t("sticky.delete")} (kept 7 days in the bar's notes panel)`} aria-label={t("sticky.delete")} data-testid="sticky-window-delete" onClick={() => act(ipc.stickyDelete(note.id))}>
          <Trash2 size={13} />
        </button>
        <button className="lb-sticky-btn" title={t("sticky.popIn")} aria-label={t("sticky.popIn")} onClick={() => act(ipc.stickySetOut(note.id, false))}>
          <X size={14} />
        </button>
      </div>
      {colors && (
        <div className="flex shrink-0 justify-center py-1.5" style={{ background: c.strip }}>
          <ColorDots
            value={note.color}
            label={t("sticky.color")}
            onPick={(color) => {
              setColors(false);
              act(ipc.stickySave({ ...note, color }));
            }}
          />
        </div>
      )}
      <NoteText
        note={note}
        autoFocus={!note.text}
        placeholder={t("sticky.placeholder")}
        className="lb-sticky-text min-h-0 w-full flex-1 resize-none border-none bg-transparent px-3 py-2.5 text-[14px] leading-snug outline-none"
        style={{ color: c.ink }}
      />
    </div>
  );
}
