// What SyncFit's answers say, in plain words. Pure: scripts/check-syncfit-words.mjs checks it.

import type { SyncfitSend } from "../types/lucent";

// Plain words (Richard, 2026-12-10: « queued », « request stall restart » meant nothing to him). syncfit's reasons are
// internal tokens; this is its own table (laptop/tray/tray.ps1, SendStatus.Reasons), the raw token stays in the tooltip.
const REPAIR = "SyncFit was updated or needs repair; try again, then run install if it still fails";
const REASONS: Record<string, string> = {
  "extra-stream": "it has extra hidden data attached that SyncFit does not copy. Open it, save it as a new file and send that one",
  "source-open": "it is open in another program; save and close it, then send it again",
  busy: "SyncFit was busy with another operation; send it again",
  "source-hardlink": "it is a hard link shared with another file",
  "reparse-or-unknown-provider": "it is a link, or a cloud file that SyncFit cannot read",
  "unsafe-name": "its name has a character that cannot be used on both computers",
  "reserved-name": "its name is reserved by Windows or by Syncthing",
  "name-limit-or-non-nfc": "its name is too long or uses an unusual character form",
  "partial-name": "it looks like a temporary or partly downloaded file",
  "sibling-name-collision": "two names inside it are the same to Windows",
  "source-path-limit": "its path is too long",
  "destination-path-limit": "its path would be too long on this laptop's send folder",
  "source-changed": "it changed while it was being copied; send it again",
  "source-path-replaced": "it changed while it was being copied; send it again",
  "insufficient-space": "there is not enough free disk space",
  "entry-limit": "it has too many files",
  "live-send-limit": "too many items are already waiting to be sent",
  "content-byte-limit": "it is too large",
  "duplicate-or-nested-selection": "it was selected twice or is inside another selected folder",
  "source-is-transport-or-staging": "it is one of SyncFit's own folders",
  "source-contains-destination": "it contains SyncFit's own folders",
  "source-overlaps-private-state": "it overlaps SyncFit's own files",
  "snapshot-timeout": "reading it took too long",
  "copy-timeout": "copying it took too long",
  "worker-timeout": "the send took too long and was stopped",
  "generation-disabled-or-stale": REPAIR,
  "layout-disabled-or-stale": REPAIR,
  "layout-changed": REPAIR,
  "layout-launch-mismatch": REPAIR,
  "settings-missing": REPAIR,
  "settings-invalid": REPAIR,
  "settings-path-unresolvable": REPAIR,
  "settings-snapshot-changed": REPAIR,
  "installed-settings-required": REPAIR,
  "bundle-descriptor": REPAIR,
  "arguments-invalid": "the selection could not be passed to SyncFit",
  "no-selection": "nothing was selected",
};

const SAVE_FIRST = "; save and close it, then send it again";

export function plainReason(token: string | null | undefined): string {
  // Installation refusals append recovery commands after the code.
  const code = (token ?? "").split("\n")[0].trim();
  // A file open in its program comes as a finished sentence that names the program (SyncFit kit 7).
  return REASONS[code] ?? (code.endsWith(SAVE_FIRST) ? code : "it could not be sent");
}

/** A thrown send error (« syncfit: name.txt: extra-stream », or a sentence) in plain words. */
export function plainError(message: string): string {
  // Neither a file name nor these sentences has a colon: what follows the last one is the sentence.
  if (message.endsWith(SAVE_FIRST)) return message.slice(message.lastIndexOf(": ") + 1).trim();
  const code = Object.keys(REASONS).find((k) => message === k || message.endsWith(`: ${k}`));
  if (code) return plainReason(code);
  if (/no copied files/i.test(message)) return "no files are copied; copy them in Explorer first";
  if (/16 minutes/.test(message)) return "it has not finished after 16 minutes";
  return "it could not be sent";
}

/** The first letter as a capital, unless the sentence begins with a file's name (« model.xls is open in… »). */
export function upper(t: string): string {
  const named = (t.endsWith(SAVE_FIRST) && !t.startsWith("it is open in ")) || (/ was sent as last saved\b/.test(t) && !t.startsWith("sent as "));
  return named ? t : t.charAt(0).toUpperCase() + t.slice(1);
}

const NOTES_FOR_MS = 24 * 3_600_000;

/** What SyncFit says about files it did send, « sent as last saved at 14:02; it is open in Excel » (kit 7): information, not a
 *  warning. For a day, or until the next send. */
export function sendNotes(send: SyncfitSend | null | undefined, nowMs: number): { path: string; name: string; note: string }[] {
  // A send's own answer can come without a time: it is from now.
  if (!send || send.exit == null || nowMs - Date.parse(send.finishedAt ?? send.at ?? "") >= NOTES_FOR_MS) return [];
  return send.items.flatMap((i) => (i.state === "queued" && i.note ? [{ path: i.path, name: i.path.split(/[\\/]/).filter(Boolean).pop() ?? i.path, note: i.note }] : []));
}
