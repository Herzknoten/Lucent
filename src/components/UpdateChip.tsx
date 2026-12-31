import { Download } from "lucide-react";
import { useState } from "react";
import { ipc } from "../lib/ipc";
import { buildNumber, useUpdateState } from "../lib/updates";

/** The bar's « Update ready » pill in quiet-update mode: nothing installs until it is clicked. */
export function UpdateChip() {
  const state = useUpdateState();
  const [error, setError] = useState<string | null>(null);
  if (!state || (state.state !== "ready" && state.state !== "installing")) return null;
  const installing = state.state === "installing";
  const notes = state.state === "ready" ? state.notes : [];
  const title = installing
    ? `Installing build ${buildNumber(state.version)}: Herzbar restarts in a moment`
    : [`Build ${buildNumber(state.version)} is built and tested. Click to install (Herzbar restarts).`, ...notes.map((n) => `• ${n}`), error ? `Error: ${error}` : ""]
        .filter(Boolean)
        .join("\n");
  return (
    <button
      className="lb-update-chip lb-focus relative flex h-full shrink-0 items-center gap-1.5 border-none px-2"
      title={title}
      disabled={installing}
      data-testid="update-chip"
      onClick={() => {
        setError(null);
        ipc.updatesInstall().catch((e) => setError(String(e)));
      }}
    >
      <Download size={14} />
      <span className="text-[11.5px] font-semibold">{installing ? "Installing…" : `Update ${buildNumber(state.version)}`}</span>
      {!installing && notes[0] && <span className="lb-update-note max-w-[220px] truncate text-[11px]">{notes[0].replace(/^Build \d+:\s*/, "")}</span>}
    </button>
  );
}
