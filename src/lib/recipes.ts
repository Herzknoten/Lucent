// Recipes (`.lucent-recipe.json`): a dock layout + appearance settings in one shareable file.
// Imported files are untrusted: only whitelisted settings with the right type and range are taken,
// unknown widgets / spans are dropped, and nothing else in the file (accounts, paths, secrets) is read.
// Pure module (no React, no IPC) so the self-check can run it: node scripts/check-recipes.mjs

import type { DockPosition, GlassTint, LayoutItem, Settings, SizePreset, Span, ThemeId } from "../types/lucent";

export const RECIPE_FORMAT = "lucent-recipe";
/** Files exported under the former names (WinGloss, WinGlass) still import. */
const LEGACY_RECIPE_FORMATS: readonly unknown[] = ["wingloss-recipe", "winglass-recipe"];
export const RECIPE_VERSION = 1;
const MAX_ITEMS = 60;
const MAX_BYTES = 256 * 1024;

const THEME_IDS: ThemeId[] = ["liquid-glass", "matte-glass", "white", "beige", "black", "obsidian", "cobalt", "purple", "teal", "frost", "rose", "orange", "cerulean", "transparent", "windows-dark"];
const SIZE_IDS: SizePreset[] = ["xs", "compact", "medium", "large"];
const POSITIONS: DockPosition[] = ["bottom", "top", "left", "right"];
const TINTS: GlassTint[] = ["clear", "azure", "violet", "mint", "smoke", "rose", "amber", "ocean"];

/** The appearance settings a recipe may carry. */
export type RecipeSettings = Partial<
  Pick<Settings, "theme" | "size" | "position" | "glassTint" | "glassFrostLevel" | "glassRefraction" | "dockRadius" | "glassBulge" | "clearMode" | "musicAmbiance" | "autoHideDock">
>;

export interface Recipe {
  format: typeof RECIPE_FORMAT;
  version: number;
  name: string;
  description: string;
  settings: RecipeSettings;
  layout: { widgetId: string; span: Span; /** Pinned to this size (build 238). */ always?: Span }[];
}

const oneOf =
  <T extends string>(values: readonly T[]) =>
  (v: unknown): v is T =>
    typeof v === "string" && (values as readonly string[]).includes(v);
const inRange = (min: number, max: number) => (v: unknown): v is number => typeof v === "number" && Number.isFinite(v) && v >= min && v <= max;
const isBool = (v: unknown): v is boolean => typeof v === "boolean";

const SETTING_RULES: { [K in keyof Required<RecipeSettings>]: (v: unknown) => boolean } = {
  theme: oneOf(THEME_IDS),
  size: oneOf(SIZE_IDS),
  position: oneOf(POSITIONS),
  glassTint: oneOf(TINTS),
  glassFrostLevel: inRange(0, 1),
  glassRefraction: inRange(0.5, 2),
  dockRadius: inRange(8, 34),
  glassBulge: isBool,
  clearMode: isBool,
  musicAmbiance: isBool,
  autoHideDock: isBool,
};

const text = (v: unknown, max: number) => (typeof v === "string" ? v.replace(/[\u0000-\u001f]/g, " ").trim().slice(0, max) : "");

/**
 * Parses and validates a recipe file. `sizesOf(widgetId)` returns the widget's allowed spans, or
 * undefined for an unknown widget. Throws an Error whose message is a reason code:
 * "size" | "json" | "format" | "version" | "empty".
 */
export function parseRecipe(raw: string, sizesOf: (widgetId: string) => Span[] | undefined): Recipe {
  if (raw.length > MAX_BYTES) throw new Error("size");
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    throw new Error("json");
  }
  if (!data || typeof data !== "object" || Array.isArray(data)) throw new Error("format");
  const obj = data as Record<string, unknown>;
  if (obj.format !== RECIPE_FORMAT && !LEGACY_RECIPE_FORMATS.includes(obj.format)) throw new Error("format");
  if (typeof obj.version !== "number" || obj.version < 1 || obj.version > RECIPE_VERSION) throw new Error("version");

  const settings: RecipeSettings = {};
  const rawSettings = obj.settings && typeof obj.settings === "object" && !Array.isArray(obj.settings) ? (obj.settings as Record<string, unknown>) : {};
  for (const key of Object.keys(SETTING_RULES) as (keyof RecipeSettings)[]) {
    if (Object.hasOwn(rawSettings, key) && SETTING_RULES[key](rawSettings[key])) (settings as Record<string, unknown>)[key] = rawSettings[key];
  }

  const layout: Recipe["layout"] = [];
  let apps = false;
  for (const item of Array.isArray(obj.layout) ? obj.layout.slice(0, MAX_ITEMS) : []) {
    if (!item || typeof item !== "object") continue;
    const { widgetId, span, always } = item as Record<string, unknown>;
    if (typeof widgetId !== "string") continue;
    const sizes = sizesOf(widgetId);
    if (!sizes) continue;
    // One apps strip at most (the picker refuses a second one too).
    if (widgetId === "apps") {
      if (apps) continue;
      apps = true;
    }
    const known = (v: unknown): v is Span => typeof v === "string" && (sizes as string[]).includes(v);
    layout.push({ widgetId, span: known(span) ? span : sizes[0], ...(known(always) ? { always } : {}) });
  }
  if (layout.length === 0 && Object.keys(settings).length === 0) throw new Error("empty");
  return { format: RECIPE_FORMAT, version: RECIPE_VERSION, name: text(obj.name, 60), description: text(obj.description, 200), settings, layout };
}

/** The current dock as a recipe (only the whitelisted appearance settings). */
export function recipeFrom(name: string, description: string, settings: Settings, layout: LayoutItem[]): Recipe {
  const picked: RecipeSettings = {};
  for (const key of Object.keys(SETTING_RULES) as (keyof RecipeSettings)[]) {
    if (SETTING_RULES[key](settings[key])) (picked as Record<string, unknown>)[key] = settings[key];
  }
  return { format: RECIPE_FORMAT, version: RECIPE_VERSION, name, description, settings: picked, layout: layout.map(({ widgetId, span, always }) => ({ widgetId, span, ...(always ? { always } : {}) })) };
}

/** Settings with the recipe's appearance applied (everything else kept). */
export function applyRecipeSettings(current: Settings, recipe: Recipe): Settings {
  return { ...current, ...recipe.settings };
}

/** Ready-made recipes shown in Settings › Modules (names / descriptions are i18n keys' fallbacks). */
export const STARTER_RECIPES: (Recipe & { id: string })[] = [
  {
    id: "minimal-dock",
    format: RECIPE_FORMAT,
    version: RECIPE_VERSION,
    name: "Minimalist Dock",
    description: "Apps only, centred glass, clock at the end",
    settings: { theme: "liquid-glass", size: "medium", position: "bottom", glassTint: "clear", glassFrostLevel: 0.2, glassBulge: true, clearMode: false, autoHideDock: true },
    layout: [
      { widgetId: "apps", span: "auto" },
      { widgetId: "hidden-tray", span: "auto" },
      { widgetId: "clock", span: "1x1" },
    ],
  },
  {
    id: "power-dev",
    format: RECIPE_FORMAT,
    version: RECIPE_VERSION,
    name: "Power-User Dev Bar",
    description: "Search, apps, GitHub, AI limits, CPU / GPU / RAM and virtual desktops",
    settings: { theme: "obsidian", size: "compact", position: "top", glassTint: "smoke", clearMode: false, autoHideDock: false },
    layout: [
      { widgetId: "search", span: "2x1" },
      { widgetId: "apps", span: "auto" },
      { widgetId: "desktops", span: "2x1" },
      { widgetId: "github", span: "3x1" },
      { widgetId: "claude", span: "2x1" },
      { widgetId: "cpu", span: "1x1" },
      { widgetId: "gpu", span: "1x1" },
      { widgetId: "ram", span: "1x1" },
      { widgetId: "clipboard", span: "1x1" },
      { widgetId: "hidden-tray", span: "auto" },
      { widgetId: "clock", span: "1x1" },
    ],
  },
  {
    id: "win11-strip",
    format: RECIPE_FORMAT,
    version: RECIPE_VERSION,
    name: "Compact Windows 11 Strip",
    description: "A slim bottom bar: Start search, apps, tray, volume, network and clock",
    settings: { theme: "matte-glass", size: "compact", position: "bottom", glassTint: "clear", glassFrostLevel: 0.6, glassBulge: false, clearMode: false, autoHideDock: false },
    layout: [
      { widgetId: "search", span: "2x1" },
      { widgetId: "apps", span: "auto" },
      { widgetId: "media", span: "2x1" },
      { widgetId: "hidden-tray", span: "auto" },
      { widgetId: "network", span: "1x1" },
      { widgetId: "volume", span: "1x1" },
      { widgetId: "battery", span: "1x1" },
      { widgetId: "clock", span: "1x1" },
    ],
  },
];
