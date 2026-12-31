// The app behind a media session, from its app user model id. Pure: scripts/check-media-source.mjs checks it.

/** Firefox's id is only the hash of its default install folder. */
const KNOWN: Record<string, string> = { "308046B0AF4A39CB": "Firefox" };

/** Parts of an id that name no app: an install's hash (« Vivaldi.IPYFNCZ6UM… »), a web app's (« Chrome._crx_<32 letters> »). */
function isNoise(part: string): boolean {
  return /^crx$/i.test(part) || /^[a-p]{32}$/.test(part) || (/^[A-Z0-9]{10,}$/.test(part) && /\d/.test(part)) || /^[A-Z0-9]{20,}$/.test(part);
}

const BROWSERS = /^(vivaldi|chrome|chromium|msedge|firefox|brave|opera|thorium|waterfox|librewolf|floorp|zen|arc|whale)/i;

/** A browser, web apps included: what plays there is mostly video, so without a picture no music note either. */
export function isBrowser(aumid: string): boolean {
  return BROWSERS.test(sourceName(aumid));
}

/** "Spotify.exe" -> "Spotify", "Vivaldi.<hash>" -> "Vivaldi", "Publisher.Player_hash!App" -> "Player"; "" when unknown. */
export function sourceName(aumid: string): string {
  const [pack = "", app = ""] = aumid.split("!");
  // A packaged app often calls its entry just « App »: the package's own name says more.
  const base = app && !/^app$/i.test(app) ? app : app ? pack.replace(/_[^_]*$/, "") : pack;
  const parts = (base.split(/[\\/]/).pop() ?? "").replace(/\.exe$/i, "").split(/[._]/).filter(Boolean);
  const name = parts.filter((p) => !isNoise(p)).pop() ?? KNOWN[parts[0] ?? ""] ?? "";
  return name ? name.charAt(0).toUpperCase() + name.slice(1) : "";
}
