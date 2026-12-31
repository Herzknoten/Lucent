// The three shapes of a top / bottom bar: Settings › General and the bar's right-click menu offer the same list.

import type { TranslationKey } from "../i18n";
import type { Settings } from "../types/lucent";

export type BarStyle = "floating" | "full" | "islands";
export const BAR_STYLES: BarStyle[] = ["floating", "full", "islands"];

export const barStyle = (s: Pick<Settings, "fullWidth" | "barIslands"> | null | undefined): BarStyle => (s?.barIslands ? "islands" : s?.fullWidth ? "full" : "floating");

/** Islands are drawn: chosen, on a bar at the top or bottom. */
export const isIslands = (s: Pick<Settings, "barIslands" | "position"> | null | undefined): boolean => !!s?.barIslands && (s.position === "top" || s.position === "bottom");

/** Islands leave `fullWidth` as it was. */
export const withBarStyle = (s: Settings, to: BarStyle): Settings => (to === "islands" ? { ...s, barIslands: true } : { ...s, barIslands: false, fullWidth: to === "full" });

export const barStyleName = (id: BarStyle, t: (key: TranslationKey) => string): string => (id === "islands" ? "Islands" : t(id === "full" ? "settings.barFull" : "settings.barFloating"));
