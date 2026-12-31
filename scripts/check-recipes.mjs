// Self-check for src/lib/recipes.ts (Node >= 23 strips the TypeScript types): node scripts/check-recipes.mjs
import assert from "node:assert/strict";
import { STARTER_RECIPES, applyRecipeSettings, parseRecipe, recipeFrom } from "../src/lib/recipes.ts";

const SIZES = { apps: ["auto"], clock: ["1x1", "2x1"], search: ["2x1", "3x1"], cpu: ["1x1", "2x1", "3x1"] };
const sizesOf = (id) => (Object.hasOwn(SIZES, id) ? SIZES[id] : undefined);
const code = (fn) => {
  try {
    fn();
    return "ok";
  } catch (e) {
    return e.message;
  }
};

// A valid file round-trips; bad values are dropped, not trusted.
const good = parseRecipe(
  JSON.stringify({
    format: "lucent-recipe",
    version: 1,
    name: "  Mine\u0007 ",
    settings: { theme: "obsidian", size: "huge", glassFrostLevel: 3, glassBulge: true, accent: "#f00", monitor: "\\\\.\\DISPLAY9", __proto__: { theme: "x" } },
    layout: [{ widgetId: "apps", span: "auto" }, { widgetId: "apps", span: "auto" }, { widgetId: "clock", span: "9x9" }, { widgetId: "evil", span: "1x1" }, { widgetId: "constructor" }, null, "x"],
  }),
  sizesOf,
);
assert.equal(good.name, "Mine");
assert.deepEqual(good.settings, { theme: "obsidian", glassBulge: true });
assert.deepEqual(good.layout, [{ widgetId: "apps", span: "auto" }, { widgetId: "clock", span: "1x1" }]);

assert.equal(code(() => parseRecipe("{", sizesOf)), "json");
assert.equal(code(() => parseRecipe("[]", sizesOf)), "format");
assert.equal(code(() => parseRecipe(JSON.stringify({ format: "other", version: 1 }), sizesOf)), "format");
// Files exported under the former names (WinGloss, WinGlass) still import, normalized to the new format.
for (const format of ["wingloss-recipe", "winglass-recipe"]) {
  assert.equal(parseRecipe(JSON.stringify({ format, version: 1, layout: [{ widgetId: "clock" }] }), sizesOf).format, "lucent-recipe");
}
assert.equal(code(() => parseRecipe(JSON.stringify({ format: "lucent-recipe", version: 2 }), sizesOf)), "version");
assert.equal(code(() => parseRecipe(JSON.stringify({ format: "lucent-recipe", version: 1, layout: [{ widgetId: "nope" }] }), sizesOf)), "empty");
assert.equal(code(() => parseRecipe("x".repeat(300 * 1024), sizesOf)), "size");

// Export keeps only the appearance whitelist; apply keeps everything else.
const current = { theme: "white", size: "medium", position: "bottom", monitor: "\\\\.\\DISPLAY2", glassFrostLevel: 0.2, language: "fr" };
const out = recipeFrom("x", "", current, [{ instanceId: "a", widgetId: "clock", span: "1x1" }]);
assert.deepEqual(out.settings, { theme: "white", size: "medium", position: "bottom", glassFrostLevel: 0.2 });
assert.deepEqual(out.layout, [{ widgetId: "clock", span: "1x1" }]);
const applied = applyRecipeSettings(current, good);
assert.equal(applied.theme, "obsidian");
assert.equal(applied.monitor, "\\\\.\\DISPLAY2");
assert.equal(applied.language, "fr");

// Starters are valid recipes themselves.
for (const r of STARTER_RECIPES) {
  const again = parseRecipe(JSON.stringify(r), (id) => ["auto", "1x1", "2x1", "3x1"].includes(id) ? undefined : ["auto", "1x1", "2x1", "3x1"]);
  assert.equal(again.layout.length, r.layout.length, r.id);
  assert.deepEqual(again.settings, r.settings, r.id);
}
// A size pinned with « Always » survives export and import; an unknown one is dropped (build 238).
const pinned = parseRecipe(JSON.stringify(recipeFrom("p", "", {}, [{ instanceId: "a", widgetId: "cpu", span: "1x1", always: "3x1" }, { instanceId: "b", widgetId: "clock", span: "1x1", always: "3x1" }])), sizesOf);
assert.deepEqual(pinned.layout, [{ widgetId: "cpu", span: "1x1", always: "3x1" }, { widgetId: "clock", span: "1x1" }]);
console.log("recipes: ok");
