// The Wi-Fi list in groups, as on an iPhone (build 225; Richard, 2026-12-22: « clearer distinction between saved
// network, public network, and the rest »).

import type { WifiNetwork } from "../types/lucent";

export interface WifiGroup {
  id: "connected" | "mine" | "public" | "other";
  /** null: the connected network needs no heading. */
  title: string | null;
  nets: WifiNetwork[];
}

/** Pure: the connected network, then those Windows has saved, then open ones, then the ones that need a password.
 *  Empty groups are left out; inside a group the list keeps its order (strongest first). */
export function wifiGroups(nets: WifiNetwork[]): WifiGroup[] {
  const kind = (n: WifiNetwork): WifiGroup["id"] => (n.connected ? "connected" : n.saved ? "mine" : n.secured ? "other" : "public");
  const groups: [WifiGroup["id"], string | null][] = [["connected", null], ["mine", "My networks"], ["public", "Public networks"], ["other", "Other networks"]];
  return groups.map(([id, title]) => ({ id, title, nets: nets.filter((n) => kind(n) === id) })).filter((g) => g.nets.length > 0);
}
