import { useEffect, useState } from "react";
import { ipc, subscribe, type UpdateState } from "./ipc";

/** The quiet updater's state, pushed by the backend (`updates:state`). */
export function useUpdateState(): UpdateState | null {
  const [state, setState] = useState<UpdateState | null>(null);
  useEffect(() => {
    let live = true;
    ipc.updatesState().then((s) => live && setState(s)).catch(() => undefined);
    const off = subscribe("updates:state", setState);
    return () => {
      live = false;
      off();
    };
  }, []);
  return state;
}

/** « 2.1.5-98 » → « 98 » (the build number he follows). */
export function buildNumber(version: string): string {
  return version.split("-").pop() ?? version;
}
