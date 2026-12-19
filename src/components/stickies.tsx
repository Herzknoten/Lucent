/**
 * Sticky notes (build 111): the shared parts of the bar widget's popover and the desktop note window.
 * Notes live in the backend (`stickies.rs`, one kv row); every window hears `stickies:changed`, so an edit in one
 * place shows everywhere without polling. Typing saves 500 ms after the last key.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { ipc, subscribe, type Sticky, type StickyColor } from "../lib/ipc";

/** Close to Windows Sticky Notes: a light page and a stronger strip per color; charcoal is dark. */
export const STICKY_COLORS: Record<StickyColor, { page: string; strip: string; ink: string }> = {
  yellow: { page: "#fff7d1", strip: "#ffe66e", ink: "#1f1f1f" },
  green: { page: "#e4f9e0", strip: "#a1ef9b", ink: "#1f1f1f" },
  pink: { page: "#ffe4f1", strip: "#ffafdf", ink: "#1f1f1f" },
  purple: { page: "#f2e6ff", strip: "#d7afff", ink: "#1f1f1f" },
  blue: { page: "#e2f1ff", strip: "#9edfff", ink: "#1f1f1f" },
  gray: { page: "#f3f2f1", strip: "#e0e0e0", ink: "#1f1f1f" },
  charcoal: { page: "#3b3b3b", strip: "#696969", ink: "#f5f5f5" },
};
export const COLOR_ORDER = Object.keys(STICKY_COLORS) as StickyColor[];

export function newId(): string {
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
}

/** All notes, kept current from `stickies:changed`. */
export function useStickies(enabled = true): [Sticky[] | null, (next: Sticky[]) => void] {
  const [notes, setNotes] = useState<Sticky[] | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    ipc
      .stickyList()
      .then((n) => live && setNotes(n))
      .catch(() => live && setNotes([]));
    const off = subscribe("stickies:changed", (n) => setNotes(n));
    return () => {
      live = false;
      off();
    };
  }, [enabled]);
  return [notes, setNotes];
}

/**
 * The text of one note, editable. Local while typing (a broadcast of an older save never overwrites keystrokes),
 * saved 500 ms after the last one and when the editor goes away.
 */
/** What a note's toolbar can ask of its editor (build 142). */
export interface NoteActions {
  /** Sends the line the caret is on to Todoist and marks it « ↗ ». Resolves to what happened, for the button's hint. */
  sendLine: () => Promise<"sent" | "empty" | "failed">;
}

/** Pure: the line holding `caret`, without a checklist box, and the text with that line marked as sent. */
export function lineForTask(text: string, caret: number): { line: string; marked: string } {
  const start = text.lastIndexOf("\n", Math.max(0, caret - 1)) + 1;
  const endAt = text.indexOf("\n", caret);
  const end = endAt < 0 ? text.length : endAt;
  const raw = text.slice(start, end);
  const line = raw.replace(/^[☐☑] /, "").replace(/ ↗$/, "").trim();
  const marked = raw.endsWith(" ↗") || !line ? text : text.slice(0, start) + raw + " ↗" + text.slice(end);
  return { line, marked };
}

export function NoteText({ note, autoFocus, className, style, placeholder, actions }: { note: Sticky; autoFocus?: boolean; className?: string; style?: React.CSSProperties; placeholder: string; actions?: React.MutableRefObject<NoteActions | null> }) {
  const area = useRef<HTMLTextAreaElement | null>(null);
  const [text, setText] = useState(note.text);
  const dirty = useRef(false);
  const timer = useRef<number | undefined>(undefined);
  const latest = useRef(note);
  latest.current = note;
  const textRef = useRef(text);
  textRef.current = text;

  // Someone else changed it (the same note open in the bar and on the desktop): follow, unless mid-edit here.
  useEffect(() => {
    if (!dirty.current) setText(note.text);
  }, [note.text]);

  const flush = useCallback(() => {
    window.clearTimeout(timer.current);
    if (!dirty.current) return;
    dirty.current = false;
    void ipc.stickySave({ ...latest.current, text: textRef.current, updated: Date.now() }).catch(() => undefined);
  }, []);
  useEffect(() => flush, [flush]);
  if (actions) {
    actions.current = {
      sendLine: async () => {
        const { line, marked } = lineForTask(textRef.current, area.current?.selectionStart ?? textRef.current.length);
        if (!line) return "empty";
        try {
          const r = await ipc.todoistQuickAdd(line);
          if (r.error) return "failed";
        } catch {
          return "failed";
        }
        dirty.current = true;
        setText(marked);
        textRef.current = marked;
        flush();
        return "sent";
      },
    };
  }

  return (
    <textarea
      ref={area}
      autoFocus={autoFocus}
      value={text}
      placeholder={placeholder}
      spellCheck
      className={className}
      style={style}
      onChange={(e) => {
        dirty.current = true;
        setText(e.target.value);
        window.clearTimeout(timer.current);
        timer.current = window.setTimeout(flush, 500);
      }}
      onKeyDown={(e) => {
        // Build 130, checklist lines: Ctrl+D makes the current line a « ☐ » item, ticks it « ☑ », then plain again.
        if (!(e.ctrlKey && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "d")) return;
        e.preventDefault();
        const el = e.currentTarget;
        const { value, selectionStart: at } = el;
        const next = toggleCheckLine(value, at);
        dirty.current = true;
        setText(next.text);
        window.clearTimeout(timer.current);
        timer.current = window.setTimeout(flush, 500);
        requestAnimationFrame(() => el.setSelectionRange(next.caret, next.caret));
      }}
      onBlur={flush}
    />
  );
}

/** Pure: the line holding `caret` cycles plain -> « ☐ » -> « ☑ » -> plain; the caret keeps its place in the text. */
export function toggleCheckLine(text: string, caret: number): { text: string; caret: number } {
  const start = text.lastIndexOf("\n", Math.max(0, caret - 1)) + 1;
  const endAt = text.indexOf("\n", caret);
  const end = endAt < 0 ? text.length : endAt;
  const line = text.slice(start, end);
  const [next, shift] = line.startsWith("☐ ") ? ["☑ " + line.slice(2), 0] : line.startsWith("☑ ") ? [line.slice(2), -2] : ["☐ " + line, 2];
  return { text: text.slice(0, start) + next + text.slice(end), caret: Math.max(start, caret + shift) };
}

export function ColorDots({ value, onPick, label }: { value: StickyColor; onPick: (c: StickyColor) => void; label: string }) {
  return (
    <div role="radiogroup" aria-label={label} className="flex items-center gap-1">
      {COLOR_ORDER.map((c) => (
        <button
          key={c}
          type="button"
          role="radio"
          aria-checked={c === value}
          aria-label={c}
          className="lb-focus h-4 w-4 rounded-full border-none p-0"
          style={{ background: STICKY_COLORS[c].strip, boxShadow: c === value ? "0 0 0 2px var(--lb-accent)" : "inset 0 0 0 1px rgb(0 0 0 / .15)" }}
          onClick={() => onPick(c)}
        />
      ))}
    </div>
  );
}
