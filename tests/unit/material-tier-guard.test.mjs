// SPDX-License-Identifier: GPL-3.0-only
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { parse } from "postcss";
import { glassSurfaceOwners } from "../../scripts/glass-surface-owners.mjs";
const root = process.env.VX_ROOT ?? process.cwd();
const walk = (dir) => readdirSync(dir).flatMap((name) => {
  const path = join(dir, name);
  return statSync(path).isDirectory() ? walk(path) : [path];
});
const files = walk(join(root, "src")).map((path) => ({ path, rel: relative(root, path).split(sep).join("/") }));
const source = files.filter(({ rel }) => /\.tsx$/.test(rel) && !/\.test\.tsx$/.test(rel) && !rel.startsWith("src/visual/glass/"));
const styles = files.filter(({ rel }) => rel.endsWith(".css"));
const read = (path) => readFileSync(path, "utf8");

// Chrome tier: the only JSX owners of a lens. Everything else is solid.
const GLASS_OWNERS = new Set([
  "src/app/FloatingNav.tsx:vx-floating-nav__indicator",
  "src/features/home/LaunchConsole.tsx:vx-launch-console__selector",
  "src/features/home/LaunchConsole.tsx:vx-launch-console__folder",
  // L-03: the capsule is a control-glass surface with the C tint layered over
  // it, and Home's dock, picker, account row and hotbar are bar/control owners.
  "src/features/home/LaunchConsole.tsx:vx-launch-console__launch",
  "src/features/home/HomePage.tsx:vx-home__dock",
  "src/features/home/HomePage.tsx:vx-home__picker-glass",
  "src/features/home/HomePage.tsx:vx-home__account-glass",
  "src/features/home/HomePage.tsx:vx-home__folder",
  "src/features/home/HomeHotbar.tsx:vx-home-hotbar__bar",
  // The rain or snow notice hangs from the weather control and wears its glass.
  "src/features/home/HomeWeather.tsx:vx-home-weather__change",
  // Discover has one floating install bar. Project rows and tiles stay outside the lens tier.
  "src/features/discover/QueueDock.tsx:vx-queue-surface",
  "src/components/ui/AnchoredListbox.tsx:{className}",
  "src/components/ui/AnchoredListbox.tsx:vx-listbox-surface",
  // Lumen's model field suggests the service's models in the same listbox surface.
  "src/features/settings/ModelPicker.tsx:vx-listbox-surface",
  // The town field of the local weather lists the towns it found there too.
  "src/features/settings/WeatherPlaceField.tsx:vx-listbox-surface",
  "src/components/ui/Menu.tsx:{surfaceClass}",
  // The Add content menu handles its own keys and wears the shared menu surface.
  "src/features/library/InstanceContent.tsx:vx-menu__surface",
  // L-02: the shared bar popovers (switcher, task layer, account layer) live on
  // GLASS_LEVELS.menu through the one launcher popover surface.
  "src/components/InstanceSwitcher.tsx:vx-launcher-popover__surface",
  "src/components/ui/ToastProvider.tsx:{className}",
  // The Home pose choice is a control-glass segmented pill over the stage.
  "src/features/home/HomeAnimationSelector.tsx:vx-home-animation-selector__surface",
]);
// Weather sits on Home chrome. The pose selector is a segmented pill.
const GLASS_TRIGGERS = new Set(["src/features/home/HomeWeather.tsx"]);

test("GlassSurface is only used by chrome-tier owners", () => {
  const found = source.flatMap(({ path, rel }) => glassSurfaceOwners(rel, read(path)));
  assert.deepEqual(found.filter((owner) => !GLASS_OWNERS.has(owner)), []);
});

test("the Aurora install queue owns one fixed bar, independent of the number of projects", () => {
  const rel = "src/features/discover/QueueDock.tsx";
  const text = read(join(root, rel));
  assert.deepEqual(glassSurfaceOwners(rel, text), [rel + ":vx-queue-surface"]);
  assert.match(text, /<GlassSurface\b[^>]*variant="bar"[^>]*role="region"/);
  const rules = parse(read(join(root, "src/features/discover/queue.css")));
  let fixed = false;
  rules.walkRules(".vx-queue-anchor", rule => {
    rule.walkDecls("position", decl => { if (decl.value === "fixed") fixed = true; });
  });
  assert.ok(fixed);
});

test("only home chrome selectors opt their trigger into glass", () => {
  const offenders = source.filter(({ path, rel }) => /material="glass"/.test(read(path)) && !GLASS_TRIGGERS.has(rel)).map(({ rel }) => rel);
  assert.deepEqual(offenders, []);
});

test("listbox popups are always glass, independent of the trigger material", () => {
  const text = read(join(root, "src/components/ui/AnchoredListbox.tsx"));
  assert.match(text, /<GlassSurface variant="menu" className="vx-listbox-surface vx-overlay-motion"/);
});

test("backdrop filters belong to the glass system and approved overlays", () => {
  const ALLOWED = new Set(["src/visual/glass/glass.css"]);
  const offenders = [];
  for (const { path, rel } of styles) {
    if (ALLOWED.has(rel)) continue;
    parse(read(path)).walkDecls(/^(?:-webkit-)?backdrop-filter$/, decl => {
      if (decl.value === "none") return;
      const selector = decl.parent.selector;
      if (rel === "src/design/overlays.css") {
        if (selector === ".vx-dialog::backdrop" && decl.value === "blur(12px)") return;
        const ancestors = [];
        for (let node = decl.parent; node; node = node.parent) if (node.type === "rule") ancestors.push(node.selector);
        // Frosted material, and only while the glass system runs full glass.
        const frosted = ancestors.some(rule => rule.includes('[data-overlay-material="frosted"][data-effects="full"]')) &&
          ancestors.some(rule => rule.includes('.vx-glass-provider[data-glass-mode="full"]'));
        // Sub-windows are sheet glass in the frosted material (R12): dialogs and
        // the command palette (.vx-overlay-surface), the tour card, toasts, the drawer.
        if (frosted && /(?:\.vx-overlay-surface|\.vx-tour__card|\.vx-toast|\.vx-detail-drawer)$/.test(selector)) return;
      }
      // Frosted content panels, and only while the glass system runs full glass.
      if (rel === "src/design/panel-material.css"
        && selector.includes('[data-panel-material="frosted"][data-effects="full"]')
        && selector.includes('.vx-glass-provider[data-glass-mode="full"]')) return;
      offenders.push(`${rel}: ${selector} { backdrop-filter: ${decl.value} }`);
    });
  }
  assert.deepEqual(offenders, []);
});

test("content surface tokens are opaque in every theme", () => {
  const tokens = read(join(root, "src/design/tokens.css"));
  const offenders = [];
  for (const m of tokens.matchAll(/(--(?:surface-panel|surface-card|surface-overlay|surface-sunken))\s*:\s*([^;]+);/g))
    if (/transparent|rgba\([^)]*,\s*0?\.\d+\s*\)|rgb\([^)]*\/\s*0?\.\d+\s*\)/.test(m[2])) offenders.push(`${m[1]}: ${m[2].trim()}`);
  assert.deepEqual(offenders, []);
});

test("control and state fills remain translucent, so they cannot be treated as reading surfaces", () => {
  const tokens = read(join(root, "src/design/tokens.css"));
  for (const name of ["--surface-control", "--surface-control-hover", "--fill-hover", "--fill-selected", "--fill-pressed"]) {
    const values = [...tokens.matchAll(new RegExp(`(${name})\\s*:\\s*([^;]+);`, "g"))].map(match => match[2].trim());
    assert(values.length > 0, `${name} is defined`);
    for (const value of values) assert.match(value, /rgba?\(|transparent|var\(--surface-overlay\)|^Canvas$/, `${name}: ${value}`);
  }
});

test("feature styles never thin an opaque surface token into a translucent card", () => {
  const CHROME = new Set(["src/app/shell.css"]);
  const offenders = [];
  for (const { path, rel } of styles) {
    if (CHROME.has(rel) || rel.startsWith("src/visual/")) continue;
    for (const m of read(path).matchAll(/background(?:-color)?\s*:\s*color-mix\(\s*in srgb\s*,\s*var\(--(surface-overlay|surface-card|surface-panel|surface-sunken)\)\s*\d+%\s*,\s*transparent\s*\)/g))
      offenders.push(`${rel}: ${m[0]}`);
  }
  assert.deepEqual(offenders, []);
});

test("the legacy surface-glass token is never used outside the visual system", () => {
  const offenders = files.filter(({ rel }) => !rel.startsWith("src/visual/") && /\.(?:css|tsx?|jsx?)$/.test(rel))
    .flatMap(({ path, rel }) => [...read(path).matchAll(/var\(\s*--surface-glass\b/g)].map(() => rel));
  assert.deepEqual(offenders, []);
});
