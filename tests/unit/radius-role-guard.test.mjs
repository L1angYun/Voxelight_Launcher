// L-23: one radius per role, used everywhere.
//
// Every border-radius (and every *-radius custom property) under src/ must name
// a role token:
//   --radius-sm (6)        small parts inside: avatars, icon tiles, check marks,
//                          glyph frames, menu/listbox rows nested in a lg panel
//   --radius-md (12)       bars and inputs: window bar, hotbar, fields, cards,
//                          wells, notifications, list rows
//   --radius-lg (16)       large containers: panels, dialogs, drawers, empty
//                          states, menus and popovers
//   --radius-pill (999)    things you press: buttons, selects, nav items, chips,
//                          segmented controls, hotbar slots, launch capsule
//   --radius-window-control (8)  only the three window buttons
// plus inherit, 0 and 50% for circles.
//
// A feature-local variable is accepted when every one of its definitions is a
// role value. A few element-owned exceptions are documented below with a reason.
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parse } from "postcss";

const root = fileURLToPath(new URL("../..", import.meta.url));
const TOKENS_FILE = "src/design/tokens.css";
const ROLE_VARS = new Set([
  "--radius-sm",
  "--radius-md",
  "--radius-lg",
  "--radius-pill",
  "--radius-window-control",
]);
// The glass level variable is the effect system's own radius channel; its
// definitions (glass.css) are role values, except the menu level which the
// component styles overrides to lg (see the allowlist).
const GLASS_RADIUS_VAR = "--vx-glass-radius";

/**
 * Documented exceptions. Each entry must match exactly one declaration in the
 * repository; a stale entry fails so the allowlist cannot rot.
 */
export const RADIUS_ALLOWLIST = [
  {
    file: "src/app/shell.css",
    selectorIncludes: ".vx-floating-nav__indicator",
    prop: "border-radius",
    value: "var(--jelly-radius, 22px)",
    reason: "The jelly lens animates its radius (22 + pressure * 6 px) while it travels; it is an effect-owned morph between pill endpoints, not a control role.",
  },
  {
    file: "src/features/library/instance-detail-drawer.css",
    selectorIncludes: ".vx-detail-drawer",
    prop: "border-radius",
    value: "var(--radius-lg) 0 0 0",
    reason: "FX-14 docked sheet: only the top-left corner is free of the window edge; the other three corners are flush with the viewport.",
  },
  {
    file: "src/components/ui/fluted-surface.css",
    selectorIncludes: ".vx-fluted-band",
    prop: "border-radius",
    value: "var(--radius-lg) var(--radius-lg) 0 0",
    reason: "The P27 band is docked to the top edge of a lg dialog and follows only its two top corners.",
  },
  {
    file: "src/design/overlays.css",
    selectorIncludes: ".vx-detail-drawer",
    prop: "border-start-start-radius",
    value: "var(--vx-sheet-radius)",
    reason: "The frosted drawer reads the sheet level's radius from InstanceDetailDrawer; the sheet level is --radius-lg (16).",
  },
  {
    file: "src/visual/glass/glass.css",
    selectorIncludes: ".vx-glass-surface--menu",
    prop: "border-radius",
    value: "var(--radius-xl)",
    reason: "Effect-owned generated glass level. Every menu host overrides the surface to lg 16 (.vx-menu-popover, .vx-listbox-surface, .vx-launcher-popover__surface); the remaining token keeps the level table intact until the glass owner regenerates it.",
  },
  {
    file: "src/visual/glass/glass.css",
    selectorIncludes: ".vx-glass-surface--menu",
    prop: "--vx-glass-radius",
    value: "var(--radius-xl)",
    reason: "Same generated menu level as the border-radius above; the host overrides both the custom property and the radius to lg 16.",
  },
];

const RADIUS_PROP = /^border(?:-(?:top|bottom|start|end)-(?:left|right|start|end))?-radius$/;
const CUSTOM_RADIUS_PROP = /^--[\w-]*radius$/;
const WINDOW_CONTROL_SELECTOR = ".vx-window-chrome__controls";

function normalize(value) {
  return value.replace(/\s+/g, " ").trim();
}

function selectorText(declaration) {
  return declaration.parent?.type === "rule" ? normalize(declaration.parent.selector) : "";
}

function readMatches(text) {
  return [...text.matchAll(/var\(\s*(--[\w-]+)/g)].map(match => match[1]);
}

/** Split a declaration value at its outer comma level. */
function splitTopLevel(value, separator) {
  const parts = [];
  let depth = 0, quote = "", start = 0;
  for (let at = 0; at < value.length; at += 1) {
    const character = value[at];
    if (character === "\\") { at += 1; continue; }
    if (quote) { if (character === quote) quote = ""; continue; }
    if (character === '"' || character === "'") { quote = character; continue; }
    if (character === "(") depth += 1;
    else if (character === ")") depth -= 1;
    else if (!depth && separator.test(character)) {
      if (value.slice(start, at).trim()) parts.push(value.slice(start, at).trim());
      start = at + 1;
    }
  }
  if (value.slice(start).trim()) parts.push(value.slice(start).trim());
  return parts;
}

/** True when the value, after its var() references, splits into only 0 and 50%. */
function residualIsRoleShape(residual) {
  return residual.split(/[\s,/]+/).filter(Boolean).every(token => token === "0" || token === "50%");
}

/**
 * Resolve a declaration value against the role tokens and the collected
 * feature-variable definitions. Returns { ok, detail }.
 */
export function radiusValueIsRole(value, definitions = new Map(), seen = new Set()) {
  const text = normalize(value);
  if (text === "inherit") return { ok: true };
  let residual = "";
  for (let at = 0; at < text.length;) {
    if (text.slice(at, at + 4) !== "var(") { residual += text[at]; at += 1; continue; }
    let depth = 1, end = at + 4;
    for (; end < text.length && depth; end += 1) {
      if (text[end] === "(") depth += 1;
      else if (text[end] === ")") depth -= 1;
    }
    if (depth) return { ok: false, detail: `unbalanced var() in "${value}"` };
    const inside = text.slice(at + 4, end - 1);
    const [head, ...rest] = splitTopLevel(inside, /,/);
    const name = (head ?? "").trim();
    if (!/^--[\w-]+$/.test(name)) return { ok: false, detail: `invalid var() name in "${value}"` };
    if (!ROLE_VARS.has(name) && name !== GLASS_RADIUS_VAR) {
      const definitionsForName = definitions.get(name);
      if (!definitionsForName?.length) return { ok: false, detail: `unresolved feature radius variable ${name}` };
      if (seen.has(name)) return { ok: false, detail: `cyclic radius variable ${name}` };
      const next = new Set(seen).add(name);
      for (const definition of definitionsForName) {
        const nested = radiusValueIsRole(definition, definitions, next);
        if (!nested.ok) return { ok: false, detail: `${name} resolves to ${definition}: ${nested.detail}` };
      }
    }
    // The fallback is only reached when the custom property is not set; for the
    // documented runtime variables (jelly, sheet) the declaration itself is
    // allowlisted, so a fallback does not need to be a role value here.
    void rest;
    residual += " ";
    at = end;
  }
  if (!residualIsRoleShape(residual)) {
    return { ok: false, detail: `"${value}" is not a role token, 0, 50% or inherit` };
  }
  return { ok: true };
}

function matchesAllowlist(entry, { file, selector, prop, value }) {
  if (entry.file !== file || entry.prop !== prop) return false;
  if (normalize(entry.value) !== normalize(value)) return false;
  if (entry.selectorIncludes && !selector.includes(entry.selectorIncludes)) return false;
  return true;
}

function collectCssFiles(directory, rootDir) {
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const full = join(directory, entry.name);
    if (entry.isDirectory()) files.push(...collectCssFiles(full, rootDir));
    else if (entry.name.endsWith(".css")) files.push({ full, rel: relative(rootDir, full).split(sep).join("/") });
  }
  return files;
}

function collectTsxFiles(directory, rootDir) {
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const full = join(directory, entry.name);
    if (entry.isDirectory()) files.push(...collectTsxFiles(full, rootDir));
    else if (entry.name.endsWith(".tsx") && !entry.name.endsWith(".test.tsx")) {
      files.push({ full, rel: relative(rootDir, full).split(sep).join("/") });
    }
  }
  return files;
}

/** Scan a CSS source. Exported for the fixture tests. */
export function scanRadiusRoles(css, file = "src/features/demo.css", allowlist = RADIUS_ALLOWLIST) {
  const sheet = parse(css, { from: file });
  const definitions = new Map();
  const declarations = [];
  sheet.walkDecls(declaration => {
    const prop = declaration.prop.trim();
    if (!CUSTOM_RADIUS_PROP.test(prop) || file === TOKENS_FILE) return;
    const list = definitions.get(prop) ?? [];
    list.push(declaration.value);
    definitions.set(prop, list);
  });
  sheet.walkDecls(declaration => {
    const prop = declaration.prop.trim();
    if (!RADIUS_PROP.test(prop) && !CUSTOM_RADIUS_PROP.test(prop)) return;
    if (file === TOKENS_FILE && CUSTOM_RADIUS_PROP.test(prop)) return;
    declarations.push({
      file,
      line: declaration.source?.start?.line ?? 0,
      selector: selectorText(declaration),
      prop,
      value: declaration.value,
    });
  });
  const used = new Map();
  const errors = [];
  for (const item of declarations) {
    const { file: name, selector, prop, value } = item;
    if (readMatches(value).includes("--radius-window-control")
      && !(name === "src/app/shell.css" && selector.includes(WINDOW_CONTROL_SELECTOR))) {
      errors.push(`${name}:${item.line}: --radius-window-control is reserved for the window controls (${WINDOW_CONTROL_SELECTOR})`);
    }
    const allowed = allowlist.filter(entry => matchesAllowlist(entry, item));
    if (allowed.length) {
      for (const entry of allowed) used.set(entry, (used.get(entry) ?? 0) + 1);
      continue;
    }
    const resolved = radiusValueIsRole(value, definitions);
    if (!resolved.ok) {
      errors.push(`${name}:${item.line}: ${selector || "(at-rule)"} { ${prop}: ${value} } ${resolved.detail}`);
    }
  }
  return { errors, used, declarations: declarations.length };
}

/** Full repository scan; also rejects inline `borderRadius` styles. */
export function scanRadii(rootDir = root, allowlist = RADIUS_ALLOWLIST) {
  const files = collectCssFiles(join(rootDir, "src"), rootDir).sort((a, b) => a.rel.localeCompare(b.rel));
  const errors = [];
  const used = new Map();
  let declarations = 0;
  for (const { full, rel } of files) {
    const result = scanRadiusRoles(readFileSync(full, "utf8"), rel, allowlist);
    errors.push(...result.errors);
    result.used.forEach((count, entry) => used.set(entry, (used.get(entry) ?? 0) + count));
    declarations += result.declarations;
  }
  for (const entry of allowlist) {
    const count = used.get(entry) ?? 0;
    if (count === 0) errors.push(`stale radius allowlist entry: ${entry.file} ${entry.prop} (${entry.reason})`);
    else if (count > 1) errors.push(`radius allowlist entry matches ${count} declarations, expected one: ${entry.file} ${entry.prop}`);
  }
  for (const { full, rel } of collectTsxFiles(join(rootDir, "src"), rootDir)) {
    const text = readFileSync(full, "utf8");
    if (/\bborderRadius\s*:/.test(text)) errors.push(`${rel}: inline borderRadius is not a role token; use a class from the radius roles`);
  }
  return { errors, scannedFiles: files.length, declarations };
}

test("radiusValueIsRole accepts one role per role and the documented shapes", () => {
  const definitions = new Map([
    ["--menu-item-radius", ["var(--radius-sm)"]],
    ["--vx-choice-radius", ["var(--radius-md)", "var(--radius-pill)"]],
  ]);
  for (const value of [
    "var(--radius-sm)", "var(--radius-md)", "var(--radius-lg)", "var(--radius-pill)",
    "var(--radius-window-control)", "inherit", "0", "50%",
    "var(--radius-lg) 0 0 0", "var(--radius-lg) var(--radius-lg) 0 0",
    "var(--vx-glass-radius, var(--radius-md))", "var(--menu-item-radius)", "var(--vx-choice-radius)",
  ]) assert.equal(radiusValueIsRole(value, definitions).ok, true, value);
  for (const value of [
    "20px", "999px", "var(--radius-xl)", "calc(var(--radius-lg) - var(--space-1))",
    "var(--jelly-radius, 22px)", "var(--unknown-radius)", "12px 0 0 0",
  ]) assert.equal(radiusValueIsRole(value, definitions).ok, false, value);
});

test("scanRadiusRoles reports role violations and honours the allowlist", () => {
  const css = `
    .a { border-radius: var(--radius-lg); }
    .b { border-top-left-radius: 0; }
    .c { border-radius: 50%; }
    .d { border-radius: var(--radius-xl); }
    .e { --local-radius: var(--radius-sm); border-radius: var(--local-radius); }
    .f { border-radius: var(--jelly-radius, 22px); }
    .g { border-radius: var(--radius-window-control); }
    .h { border-radius: 8px; }
  `;
  const allowlist = [{
    file: "src/features/demo.css", selectorIncludes: ".f", prop: "border-radius",
    value: "var(--jelly-radius, 22px)", reason: "fixture",
  }];
  const result = scanRadiusRoles(css, "src/features/demo.css", allowlist);
  assert.equal(result.declarations, 9);
  assert.equal(result.errors.filter(error => error.includes(".d ")).length, 1);
  assert.equal(result.errors.filter(error => error.includes(".f ")).length, 0);
  assert.equal(result.errors.filter(error => error.includes("--radius-window-control")).length, 1);
  assert.equal(result.errors.filter(error => error.includes(".h ")).length, 1);
});

test("scanRadii refuses window-control outside the window chrome and inline borderRadius", () => {
  const sandbox = mkdtempSync(join(tmpdir(), "vx-radius-role-"));
  try {
    mkdirSync(join(sandbox, "src/app"), { recursive: true });
    mkdirSync(join(sandbox, "src/features/demo"), { recursive: true });
    writeFileSync(join(sandbox, "src/app/shell.css"), "@layer features { .vx-window-chrome__controls .vx-button { border-radius: var(--radius-window-control); } }");
    writeFileSync(join(sandbox, "src/features/demo/demo.css"), "@layer features { .demo { border-radius: var(--radius-window-control); } }");
    writeFileSync(join(sandbox, "src/features/demo/Demo.tsx"), "export const Demo = () => <div style={{ borderRadius: 8 }} />;");
    const result = scanRadii(sandbox, []);
    assert.equal(result.errors.some(error => error.includes("src/app/shell.css")), false);
    assert.equal(result.errors.some(error => error.includes("src/features/demo/demo.css")), true);
    assert.equal(result.errors.some(error => error.includes("Demo.tsx")), true);
  } finally {
    rmSync(sandbox, { recursive: true, force: true });
  }
});

test("src/ has a role value on every radius", () => {
  const result = scanRadii(root);
  assert.ok(result.scannedFiles > 50, `expected the src/ stylesheets, found ${result.scannedFiles}`);
  assert.ok(result.declarations > 150, `expected the radius census, found ${result.declarations}`);
  assert.deepEqual(result.errors, [], result.errors.join("\n"));
});
