# Credits

## Orchard Core (concepts only)

Lucent's module vocabulary borrows ideas from [Orchard Core](https://github.com/OrchardCMS/OrchardCore),
the open-source .NET CMS by the .NET Foundation and contributors, licensed under the BSD 3-Clause License
([LICENSE.txt](https://github.com/OrchardCMS/OrchardCore/blob/main/LICENSE.txt)).

Ideas taken, re-implemented from scratch in TypeScript and Rust:

- **Modules you can switch on and off** (Orchard "features"): Settings › Modules hides a widget module from the
  dock and the picker without losing its place in the layout (`disabledModules`).
- **Recipes**: a JSON file that sets up a site in one step in Orchard; here a `.lucent-recipe.json` holds a dock
  layout and its look (`src/lib/recipes.ts`), with three starter recipes and import / export.
- **Declared capabilities per module** (Orchard module manifests): each widget lists what it reads or changes on
  the PC (`capabilities` in `src/widgets/WidgetRegistry.ts`), shown as badges in Settings › Modules.

No Orchard Core source code, assets or text are included in Lucent.

## Smooth (concepts only)

The bar's movement (build 242) learned from [Smooth](https://github.com/fursonek/smooth) by fursonek, a bar for
Windows 11 written in Rust. Its `motion`, `shapes` and `compose` crates are MIT or Apache-2.0, its shell is GPL-3.0.

Ideas taken, written from scratch in TypeScript and CSS (`src/lib/spring.ts`, `glide.ts`, `bloom.ts`):

- one table of springs named after what they are for, with a calm style and three speeds;
- the bar arriving in a wave that starts at the pointer, light spreading from the point of a press, icons that give
  way, hop while their app opens and dip when it closes, cards that grow out of what was clicked;
- the optional bar style « Islands » (build 243): separate capsules beside a pill in the middle, which grows into a
  panel (`src/lib/isles.ts`, `src/components/CentrePill.tsx`, `HomePanel.tsx`).

No Smooth source code, assets or text are included.

## Libraries

Runtime dependencies keep their own licenses, listed in `package.json` and `src-tauri/Cargo.toml`
(Tauri, React, lucide-react, the `windows` crate, rusqlite, reqwest and the others).
