// Syncthing's folders without its web page (Richard, 2026-12-10: « replaces the syncthing website … pause and restart
// that specific folder for a deck sync when im editing a deck on powerpoint »; « add folders remove organize as well »).
// Opened from the syncfit flyout. All changes go through win32/syncthing.rs (the REST API); syncfit's own folders are
// shown locked and the backend refuses to change them. Order, pins and groups are Herzbar's own (Syncthing has none).

import { ChevronDown, ChevronUp, FolderOpen, GripVertical, Lock, Pause, Pin, Play, Plus, Presentation, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { PanelHeader, PanelLinks, PanelSection } from "../components/ui";
import { NOT_RUNNING, onlyOpenElsewhere, STARTING } from "../lib/health";
import { errorMessage, ipc, subscribe } from "../lib/ipc";
import { useLocalState } from "../lib/hooks";
import type { SyncthingDevice, SyncthingEdit, SyncthingFolder, SyncthingOverview } from "../types/lucent";

const KINDS: [string, string][] = [
  ["sendonly", "Send only"],
  ["sendreceive", "Send & receive"],
  ["receiveonly", "Receive only"],
];
const KIND_LABEL = Object.fromEntries(KINDS) as Record<string, string>;

export type Organize = { order: string[]; pinned: string[]; groups: Record<string, string>; groupNames: string[] };
const EMPTY: Organize = { order: [], pinned: [], groups: {}, groupNames: ["Active comps", "Classes"] };

function ago(iso: string | null, nowMs = Date.now()): string | null {
  if (!iso) return null;
  const t = Date.parse(iso);
  if (!Number.isFinite(t)) return null;
  const m = Math.round((nowMs - t) / 60_000);
  if (m < 1) return "just now";
  if (m < 60) return `${m} min ago`;
  if (m < 1440) return `${Math.round(m / 60)} h ago`;
  return `${Math.round(m / 1440)} d ago`;
}

/** One followed document's line (« Sync my edits »). */
export function editText(e: SyncthingEdit): string {
  switch (e.phase) {
    case "saving":
      return `OneDrive is saving ${e.file}…`;
    case "syncing":
      return `Syncing your edits to ${e.file}…`;
    case "closed":
      return `Closed ${e.file}, waiting for OneDrive's last save`;
    default:
      return `Editing ${e.file}, syncs when OneDrive saves it locally`;
  }
}

/** The row's state line. */
export function folderState(f: SyncthingFolder): { text: string; tone?: "amber" | "red" | "accent" } {
  if (f.paused) return { text: "Paused", tone: "amber" };
  if (f.edit) return { text: f.edit.phase === "editing" ? `Editing ${f.edit.file}` : editText(f.edit), tone: f.edit.phase === "editing" || f.edit.phase === "closed" ? "amber" : "accent" };
  if (f.state === "error" || f.errors > 0) return { text: f.errors > 0 ? `Error, ${f.errors} item${f.errors === 1 ? "" : "s"}` : "Error", tone: "red" };
  if (f.state === "syncing" || f.state === "sync-preparing") return { text: `Syncing ${Math.floor(f.completion ?? 0)}%`, tone: "accent" };
  if (f.state === "scanning" || f.state === "scan-waiting") return { text: "Scanning", tone: "accent" };
  if (f.needItems > 0) return { text: `Out of sync, ${f.needItems} item${f.needItems === 1 ? "" : "s"}`, tone: "amber" };
  if (f.state === "idle") return { text: "Up to date" };
  return { text: f.state === "unknown" ? "Waiting for Syncthing" : f.state };
}

/** Pinned first, then by group (in the group list's order, ungrouped last), then Herzbar's order, then by name. */
export function arrange(folders: SyncthingFolder[], o: Organize): { group: string | null; folders: SyncthingFolder[] }[] {
  const rank = (f: SyncthingFolder) => {
    const i = o.order.indexOf(f.id);
    return i < 0 ? Number.MAX_SAFE_INTEGER : i;
  };
  // syncfit's read-only folders always last.
  const sorted = [...folders].sort((a, b) => Number(a.locked) - Number(b.locked) || rank(a) - rank(b) || a.label.localeCompare(b.label));
  const out: { group: string | null; folders: SyncthingFolder[] }[] = [];
  const pinned = sorted.filter((f) => o.pinned.includes(f.id));
  if (pinned.length) out.push({ group: "Pinned", folders: pinned });
  const rest = sorted.filter((f) => !o.pinned.includes(f.id));
  for (const g of o.groupNames) {
    const inGroup = rest.filter((f) => o.groups[f.id] === g);
    if (inGroup.length) out.push({ group: g, folders: inGroup });
  }
  const other = rest.filter((f) => !o.groups[f.id] || !o.groupNames.includes(o.groups[f.id]));
  if (other.length) out.push({ group: out.length ? "Other" : null, folders: other });
  return out;
}

function Tone({ tone, children }: { tone?: "amber" | "red" | "accent"; children: React.ReactNode }) {
  const color = tone === "amber" ? "var(--lb-amber)" : tone === "red" ? "var(--lb-red)" : tone === "accent" ? "var(--lb-accent)" : undefined;
  return <span style={color ? { color } : undefined}>{children}</span>;
}

function IconButton(props: { label: string; onClick: () => void; disabled?: boolean; active?: boolean; children: React.ReactNode; testId?: string }) {
  return (
    <button
      className="lb-icon-btn lb-focus flex h-6 w-6 shrink-0 items-center justify-center"
      aria-label={props.label}
      title={props.label}
      disabled={props.disabled}
      onClick={(e) => {
        e.stopPropagation();
        props.onClick();
      }}
      style={props.active ? { color: "var(--lb-accent)" } : undefined}
      data-testid={props.testId}
    >
      {props.children}
    </button>
  );
}

function Row({ f, busy, act, onEdit }: { f: SyncthingFolder; busy: boolean; act: (what: () => Promise<unknown>) => void; onEdit: () => void }) {
  const st = folderState(f);
  // The line says when Syncthing last looked, not when a file last changed: an idle, healthy folder read « 8 h
  // ago » and looked stale (build 207; Richard, 2026-12-20: « it says last updated 8 hrs ago but should be just
  // now »). The last change is in the tooltip.
  const checked = ago(f.lastScan);
  const changed = ago(f.lastFileAt);
  const detail = [f.edit ? editText(f.edit) : null, changed ? `Last file change ${changed}` : "No file change recorded"].filter(Boolean).join(" · ");
  return (
    <div
      className={`lb-row flex items-center gap-1.5 rounded-lg px-1.5 py-1 ${f.locked ? "" : "cursor-pointer"}`}
      data-testid="sync-folder"
      data-state={f.paused ? "paused" : f.state}
      onClick={f.locked ? undefined : onEdit}
      title={f.path}
    >
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1 truncate text-[12.5px] font-semibold">
          {f.locked && <Lock size={11} className="shrink-0 lb-faint" aria-label="syncfit's folder: read only" />}
          <span className="truncate">{f.label}</span>
        </div>
        <div className="truncate text-[11px] lb-muted" title={detail} data-testid="sync-folder-when">
          <Tone tone={st.tone}>{st.text}</Tone>
          {checked && !f.edit ? ` · checked ${checked}` : ""}
        </div>
        {f.errorText &&
          (onlyOpenElsewhere(f) ? (
            <div className="truncate text-[10.5px] lb-faint" title={f.errorText} data-testid="sync-folder-open-elsewhere">
              1 file open in another app; it syncs when closed
            </div>
          ) : (
            <div className="truncate text-[10.5px]" style={{ color: "var(--lb-red)" }} title={f.errorText} data-testid="sync-folder-error">
              {f.errorText}
            </div>
          ))}
      </div>
      {!f.locked && (
        <>
          <IconButton
            label={f.autoPause ? "Sync my edits: on (click to stop)" : "Sync my edits: rescan a deck open in PowerPoint (or Word, Excel) as soon as OneDrive saves it here"}
            active={f.autoPause}
            disabled={busy}
            onClick={() => act(() => ipc.syncthingSetAutoPause(f.id, !f.autoPause))}
            testId="sync-folder-auto"
          >
            <Presentation size={13} />
          </IconButton>
          <IconButton label="Rescan now" disabled={busy || f.paused} onClick={() => act(() => ipc.syncthingRescan(f.id))}>
            <RefreshCw size={13} />
          </IconButton>
          <IconButton label={f.paused ? "Resume" : "Pause"} disabled={busy} onClick={() => act(() => ipc.syncthingSetPaused(f.id, !f.paused))} testId="sync-folder-pause">
            {f.paused ? <Play size={13} /> : <Pause size={13} />}
          </IconButton>
        </>
      )}
    </div>
  );
}

function Field(props: { label: string; children: React.ReactNode }) {
  return (
    <label className="mb-1.5 block text-[11.5px]">
      <span className="mb-0.5 block lb-muted">{props.label}</span>
      {props.children}
    </label>
  );
}

const inputClass = "lb-focus w-full rounded-md border px-2 py-1 text-[12px]";
const inputStyle = { background: "var(--lb-card)", color: "var(--lb-text)", borderColor: "var(--lb-track)" };

function KindPicker({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  return (
    <div className="flex gap-1" role="radiogroup">
      {KINDS.map(([id, label]) => (
        <button
          key={id}
          role="radio"
          aria-checked={value === id}
          className="lb-focus flex-1 rounded-md border-none px-1 py-1 text-[11px] font-semibold"
          style={{ background: value === id ? "var(--lb-accent)" : "var(--lb-card)", color: value === id ? "#fff" : "var(--lb-text)" }}
          onClick={() => onChange(id)}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

function DevicePicker({ devices, value, onChange }: { devices: SyncthingDevice[]; value: string[]; onChange: (v: string[]) => void }) {
  if (!devices.length) return <div className="text-[11px] lb-muted">No other devices in Syncthing.</div>;
  return (
    <div className="flex flex-col gap-0.5">
      {devices.map((d) => (
        <label key={d.id} className="flex cursor-pointer items-center gap-2 text-[12px]">
          <input
            type="checkbox"
            checked={value.includes(d.id)}
            onChange={(e) => onChange(e.target.checked ? [...value, d.id] : value.filter((x) => x !== d.id))}
            style={{ accentColor: "var(--lb-accent)" }}
          />
          {d.name}
          <span className="text-[10.5px] lb-faint">{d.connected ? "connected" : "offline"}</span>
        </label>
      ))}
    </div>
  );
}

const names = (devices: SyncthingDevice[], ids: string[]) => ids.map((id) => devices.find((d) => d.id === id)?.name ?? id.slice(0, 7)).join(", ") || "no other device";

function AddFolder({ devices, onDone }: { devices: SyncthingDevice[]; onDone: (msg?: string) => void }) {
  const [path, setPath] = useState("");
  const [label, setLabel] = useState("");
  const [kind, setKind] = useState("sendonly");
  const recDev = devices.filter((d) => /rec-?dev/i.test(d.name)).map((d) => d.id);
  const [shareWith, setShareWith] = useState<string[]>(recDev);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const pick = () =>
    void ipc.pickFolder().then((p) => {
      if (!p) return;
      setPath(p);
      if (!label) setLabel(p.split(/[\\/]/).filter(Boolean).pop() ?? "");
    });
  const add = () => {
    setBusy(true);
    setError(null);
    ipc
      .syncthingAddFolder(label, path, kind, shareWith)
      .then(() => onDone(`Now syncing « ${label} »`))
      .catch((e) => setError(errorMessage(e)))
      .finally(() => setBusy(false));
  };
  return (
    <PanelSection title="Add a folder">
      <Field label="Folder on this PC">
        <div className="flex gap-1">
          <input className={inputClass} style={inputStyle} value={path} onChange={(e) => setPath(e.target.value)} placeholder="C:\..." data-testid="sync-add-path" />
          <button className="lb-icon-btn lb-focus h-7 shrink-0 px-2 text-[11.5px]" onClick={pick}>
            Choose…
          </button>
        </div>
      </Field>
      <Field label="Name">
        <input className={inputClass} style={inputStyle} value={label} onChange={(e) => setLabel(e.target.value)} />
      </Field>
      <Field label="Type">
        <KindPicker value={kind} onChange={setKind} />
      </Field>
      <Field label="Share with">
        <DevicePicker devices={devices} value={shareWith} onChange={setShareWith} />
      </Field>
      {path && label && (
        <div className="mb-1.5 rounded-md px-2 py-1 text-[11.5px]" style={{ background: "var(--lb-card)" }} data-testid="sync-add-summary">
          Syncthing will share « {label} » ({path}) with {names(devices, shareWith)}, {KIND_LABEL[kind]?.toLowerCase()}.
        </div>
      )}
      {error && <div className="mb-1 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
      <div className="flex justify-end gap-1.5">
        <button className="lb-icon-btn lb-focus h-7 px-2.5 text-[11.5px]" onClick={() => onDone()}>
          Cancel
        </button>
        <button
          className="lb-focus h-7 rounded-md border-none px-2.5 text-[11.5px] font-semibold"
          style={{ background: "var(--lb-accent)", color: "#fff", opacity: busy || !path || !label.trim() ? 0.5 : 1 }}
          disabled={busy || !path || !label.trim()}
          onClick={add}
          data-testid="sync-add-confirm"
        >
          {busy ? "Adding…" : "Start syncing"}
        </button>
      </div>
    </PanelSection>
  );
}

function EditFolder(props: {
  f: SyncthingFolder;
  devices: SyncthingDevice[];
  organize: Organize;
  setOrganize: (o: Organize) => void;
  onDone: (msg?: string) => void;
}) {
  const { f, devices, organize, setOrganize, onDone } = props;
  const [label, setLabel] = useState(f.label);
  const [kind, setKind] = useState(f.type);
  const [shareWith, setShareWith] = useState(f.devices);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const changed = label.trim() !== f.label || kind !== f.type || [...shareWith].sort().join() !== [...f.devices].sort().join();
  const run = (what: () => Promise<unknown>, msg?: string) => {
    setBusy(true);
    setError(null);
    what()
      .then(() => onDone(msg))
      .catch((e) => setError(errorMessage(e)))
      .finally(() => setBusy(false));
  };
  const save = () =>
    run(() =>
      ipc.syncthingEditFolder(f.id, {
        label: label.trim() !== f.label ? label.trim() : undefined,
        kind: kind !== f.type ? kind : undefined,
        devices: [...shareWith].sort().join() !== [...f.devices].sort().join() ? shareWith : undefined,
      }),
    );
  const group = organize.groups[f.id] ?? "";
  const pinned = organize.pinned.includes(f.id);
  return (
    <PanelSection title={f.label}>
      <div className="mb-1.5 truncate text-[11px] lb-faint" title={f.path}>
        {f.path}
      </div>
      <Field label="Name">
        <input className={inputClass} style={inputStyle} value={label} onChange={(e) => setLabel(e.target.value)} />
      </Field>
      <Field label="Type">
        <KindPicker value={kind} onChange={setKind} />
      </Field>
      <Field label="Share with">
        <DevicePicker devices={devices} value={shareWith} onChange={setShareWith} />
      </Field>
      <label className="mb-1.5 flex cursor-pointer items-start justify-between gap-3 text-[12px]">
        <span>
          Sync my edits
          <span className="block text-[10.5px] lb-faint">
            While PowerPoint (or Word, Excel) has a file from here open, Herzbar rescans it as soon as OneDrive writes your edits to this PC, and again after you close it. Nothing is paused. OneDrive saves AutoSave edits here every so often or when you close the file, so save and close sends them out fastest.
          </span>
        </span>
        <input
          type="checkbox"
          className="mt-0.5"
          checked={f.autoPause}
          disabled={busy}
          onChange={(e) => run(() => ipc.syncthingSetAutoPause(f.id, e.target.checked))}
          style={{ accentColor: "var(--lb-accent)" }}
        />
      </label>
      <Field label="Group in this list">
        <div className="flex gap-1">
          <select
            className={inputClass}
            style={inputStyle}
            value={group}
            onChange={(e) => setOrganize({ ...organize, groups: { ...organize.groups, [f.id]: e.target.value } })}
          >
            <option value="">None</option>
            {organize.groupNames.map((g) => (
              <option key={g} value={g}>
                {g}
              </option>
            ))}
          </select>
          <button
            className="lb-icon-btn lb-focus flex h-7 shrink-0 items-center gap-1 px-2 text-[11.5px]"
            onClick={() => setOrganize({ ...organize, pinned: pinned ? organize.pinned.filter((x) => x !== f.id) : [...organize.pinned, f.id] })}
            style={pinned ? { color: "var(--lb-accent)" } : undefined}
          >
            <Pin size={12} />
            {pinned ? "Unpin" : "Pin to top"}
          </button>
        </div>
      </Field>
      {error && <div className="mb-1 text-[11.5px]" style={{ color: "var(--lb-red)" }}>{error}</div>}
      {confirmRemove ? (
        <div className="mb-1.5 rounded-md px-2 py-1.5 text-[11.5px]" style={{ background: "var(--lb-card)" }}>
          Stop syncing « {f.label} »? Syncthing forgets this folder on this PC. The files in it stay where they are; nothing is deleted.
          <div className="mt-1.5 flex justify-end gap-1.5">
            <button className="lb-icon-btn lb-focus h-7 px-2.5 text-[11.5px]" onClick={() => setConfirmRemove(false)}>
              Keep syncing
            </button>
            <button
              className="lb-focus h-7 rounded-md border-none px-2.5 text-[11.5px] font-semibold"
              style={{ background: "var(--lb-red)", color: "#fff" }}
              disabled={busy}
              onClick={() => run(() => ipc.syncthingRemoveFolder(f.id), `Stopped syncing « ${f.label} »; its files are still there`)}
              data-testid="sync-remove-confirm"
            >
              Stop syncing
            </button>
          </div>
        </div>
      ) : null}
      <div className="flex flex-wrap items-center justify-between gap-1.5">
        <div className="flex gap-1.5">
          <button className="lb-icon-btn lb-focus flex h-7 items-center gap-1 px-2 text-[11.5px]" onClick={() => void ipc.openPath(f.path).catch(() => undefined)}>
            <FolderOpen size={12} /> Open
          </button>
          {!confirmRemove && (
            <button className="lb-icon-btn lb-focus h-7 px-2 text-[11.5px]" style={{ color: "var(--lb-red)" }} onClick={() => setConfirmRemove(true)} data-testid="sync-remove">
              Stop syncing…
            </button>
          )}
        </div>
        <div className="flex gap-1.5">
          <button className="lb-icon-btn lb-focus h-7 px-2.5 text-[11.5px]" onClick={() => onDone()}>
            Done
          </button>
          {changed && (
            <button
              className="lb-focus h-7 rounded-md border-none px-2.5 text-[11.5px] font-semibold"
              style={{ background: "var(--lb-accent)", color: "#fff" }}
              disabled={busy || !label.trim()}
              onClick={save}
            >
              Save
            </button>
          )}
        </div>
      </div>
    </PanelSection>
  );
}

/** Drag the grip (or use the arrows) to reorder; groups are named here. */
function OrganizeList(props: { folders: SyncthingFolder[]; organize: Organize; setOrganize: (o: Organize) => void; onDone: () => void }) {
  const { organize, setOrganize } = props;
  const ids = useMemo(
    () => arrange(props.folders, { ...organize, pinned: [], groupNames: [] }).flatMap((g) => g.folders.map((f) => f.id)),
    [props.folders, organize],
  );
  const [dragging, setDragging] = useState<string | null>(null);
  const rows = useRef(new Map<string, HTMLDivElement>());
  const [newGroup, setNewGroup] = useState("");
  const label = (id: string) => props.folders.find((f) => f.id === id)?.label ?? id;
  const move = (id: string, to: number) => {
    const next = ids.filter((x) => x !== id);
    next.splice(Math.max(0, Math.min(to, next.length)), 0, id);
    setOrganize({ ...organize, order: next });
  };
  const onMove = (e: React.PointerEvent) => {
    if (!dragging) return;
    // The slot among the other rows: how many of their midpoints are above the pointer.
    let to = 0;
    for (const id of ids) {
      const r = id === dragging ? null : rows.current.get(id)?.getBoundingClientRect();
      if (r && e.clientY > r.top + r.height / 2) to++;
    }
    if (to !== ids.indexOf(dragging)) move(dragging, to);
  };
  return (
    <PanelSection title="Organize">
      <div onPointerMove={onMove} onPointerUp={() => setDragging(null)} onPointerCancel={() => setDragging(null)} data-testid="sync-organize">
        {ids.map((id, i) => (
          <div
            key={id}
            ref={(el) => {
              if (el) rows.current.set(id, el);
              else rows.current.delete(id);
            }}
            className="flex items-center gap-1 rounded-md px-1 py-0.5 text-[12px]"
            style={{ background: dragging === id ? "var(--lb-card)" : undefined }}
          >
            <span
              className="flex h-6 w-5 cursor-grab touch-none items-center justify-center lb-faint"
              onPointerDown={(e) => {
                (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
                setDragging(id);
              }}
              onPointerMove={onMove}
              onPointerUp={() => setDragging(null)}
              aria-label="Drag to reorder"
            >
              <GripVertical size={13} />
            </span>
            <span className="min-w-0 flex-1 truncate">{label(id)}</span>
            <select
              className="lb-focus rounded border px-1 text-[11px]"
              style={inputStyle}
              value={organize.groups[id] ?? ""}
              onChange={(e) => setOrganize({ ...organize, groups: { ...organize.groups, [id]: e.target.value } })}
              aria-label="Group"
            >
              <option value="">No group</option>
              {organize.groupNames.map((g) => (
                <option key={g} value={g}>
                  {g}
                </option>
              ))}
            </select>
            <IconButton
              label={organize.pinned.includes(id) ? "Unpin" : "Pin to top"}
              active={organize.pinned.includes(id)}
              onClick={() => setOrganize({ ...organize, pinned: organize.pinned.includes(id) ? organize.pinned.filter((x) => x !== id) : [...organize.pinned, id] })}
            >
              <Pin size={12} />
            </IconButton>
            <IconButton label="Up" disabled={i === 0} onClick={() => move(id, i - 1)}>
              <ChevronUp size={13} />
            </IconButton>
            <IconButton label="Down" disabled={i === ids.length - 1} onClick={() => move(id, i + 1)}>
              <ChevronDown size={13} />
            </IconButton>
          </div>
        ))}
      </div>
      <div className="mt-1.5 text-[11px] lb-muted">Groups</div>
      <div className="mt-0.5 flex flex-wrap gap-1">
        {organize.groupNames.map((g) => (
          <span key={g} className="flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px]" style={{ background: "var(--lb-card)" }}>
            {g}
            <button
              className="lb-focus border-none bg-transparent p-0 text-[11px] lb-faint"
              aria-label={`Remove the group ${g}`}
              onClick={() =>
                setOrganize({
                  ...organize,
                  groupNames: organize.groupNames.filter((x) => x !== g),
                  groups: Object.fromEntries(Object.entries(organize.groups).filter(([, v]) => v !== g)),
                })
              }
            >
              ×
            </button>
          </span>
        ))}
        <input
          className="lb-focus w-[110px] rounded-full border px-2 py-0.5 text-[11px]"
          style={inputStyle}
          placeholder="New group"
          value={newGroup}
          onChange={(e) => setNewGroup(e.target.value)}
          onKeyDown={(e) => {
            const g = newGroup.trim();
            if (e.key === "Enter" && g && !organize.groupNames.includes(g)) {
              setOrganize({ ...organize, groupNames: [...organize.groupNames, g] });
              setNewGroup("");
            }
          }}
        />
      </div>
      <div className="mt-1.5 flex justify-end">
        <button className="lb-icon-btn lb-focus h-7 px-2.5 text-[11.5px]" onClick={props.onDone}>
          Done
        </button>
      </div>
    </PanelSection>
  );
}

export function SyncFoldersView({ onBack, open }: { onBack: () => void; open: boolean }) {
  const [data, setData] = useState<SyncthingOverview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [mode, setMode] = useState<{ kind: "list" } | { kind: "add" } | { kind: "edit"; id: string } | { kind: "organize" }>({ kind: "list" });
  const [note, setNote] = useState<string | null>(null);
  const [organize, setOrganize] = useLocalState<Organize>("lucent.syncthing.organize", EMPTY);
  const [starting, setStarting] = useState(false);

  const load = useCallback(() => {
    ipc
      .syncthingOverview()
      .then((d) => {
        setData(d);
        setError(null);
      })
      .catch((e) => setError(errorMessage(e)));
  }, []);

  useEffect(() => {
    if (!open) return;
    load();
    let timer = 0;
    const off = subscribe("syncthing:changed", () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(load, 250);
    });
    return () => {
      off();
      window.clearTimeout(timer);
    };
  }, [open, load]);

  // Starting (it can take a few minutes after a restart): look again until it answers.
  useEffect(() => {
    if (!open || error !== STARTING) return;
    const timer = window.setInterval(load, 3_000);
    return () => window.clearInterval(timer);
  }, [open, error, load]);

  const act = (id: string) => (what: () => Promise<unknown>) => {
    setBusy(id);
    what()
      .then(load)
      .catch((e) => setNote(errorMessage(e)))
      .finally(() => setBusy(null));
  };

  const start = () => {
    setStarting(true);
    ipc
      .syncthingStart()
      .then(async () => {
        for (let i = 0; i < 10; i++) {
          await new Promise((r) => setTimeout(r, 1500));
          try {
            setData(await ipc.syncthingOverview());
            setError(null);
            return;
          } catch (e) {
            if (errorMessage(e) !== NOT_RUNNING) return setError(errorMessage(e));
          }
        }
        setError(NOT_RUNNING);
      })
      .catch((e) => setNote(errorMessage(e)))
      .finally(() => setStarting(false));
  };

  const done = (msg?: string) => {
    setMode({ kind: "list" });
    if (msg) setNote(msg);
    load();
  };

  const folders = data?.folders ?? [];
  const editing = mode.kind === "edit" ? folders.find((f) => f.id === mode.id) : undefined;
  const paused = folders.filter((f) => f.paused && !f.locked).length;
  const syncing = folders.filter((f) => !f.paused && (f.state === "syncing" || f.state === "sync-preparing")).length;

  return (
    <div data-testid="sync-folders">
      <PanelHeader
        title="Sync folders"
        value={data ? `${folders.filter((f) => !f.locked).length}` : undefined}
        sub={error ? undefined : data ? [syncing ? `${syncing} syncing` : null, paused ? `${paused} paused` : null].filter(Boolean).join(", ") || "All up to date" : "Reading Syncthing…"}
        onBack={onBack}
      />
      {error && (
        <PanelSection>
          <div className="text-[12px]" style={{ color: error === NOT_RUNNING || error === STARTING ? undefined : "var(--lb-red)" }}>
            {error === STARTING ? `${STARTING}…` : error}
          </div>
          {error === NOT_RUNNING && (
            <button className="lb-icon-btn lb-focus mt-1 h-7 px-2.5 text-[11.5px] font-semibold" disabled={starting} onClick={start} data-testid="syncthing-start">
              {starting ? "Starting…" : "Start Syncthing"}
            </button>
          )}
        </PanelSection>
      )}
      {data && mode.kind === "list" && (
        <>
          {arrange(folders, organize).map((g) => (
            <PanelSection key={g.group ?? "all"} title={g.group ?? undefined}>
              {g.folders.map((f) => (
                <Row key={f.id} f={f} busy={busy === f.id} act={act(f.id)} onEdit={() => setMode({ kind: "edit", id: f.id })} />
              ))}
            </PanelSection>
          ))}
          {note && (
            <div className="px-2 pb-1 text-[11.5px] lb-muted" role="status">
              {note}
            </div>
          )}
        </>
      )}
      {data && mode.kind === "add" && <AddFolder devices={data.devices} onDone={done} />}
      {data && editing && <EditFolder f={editing} devices={data.devices} organize={organize} setOrganize={setOrganize} onDone={done} />}
      {data && mode.kind === "organize" && (
        <OrganizeList folders={folders.filter((f) => !f.locked)} organize={organize} setOrganize={setOrganize} onDone={() => setMode({ kind: "list" })} />
      )}
      {mode.kind === "list" && (
        <PanelLinks
          links={[
            ...(data
              ? [
                  {
                    label: (
                      <span className="flex items-center gap-1">
                        <Plus size={12} /> Add folder
                      </span>
                    ),
                    onClick: () => setMode({ kind: "add" }),
                  },
                  { label: "Organize", onClick: () => setMode({ kind: "organize" }) },
                ]
              : []),
            { label: "Syncthing page", onClick: () => void ipc.openTarget("http://127.0.0.1:8384/").catch(() => undefined) },
          ]}
        />
      )}
    </div>
  );
}
