import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { parse } from "postcss";

const root = fileURLToPath(new URL("../..", import.meta.url));

/**
 * Legacy feature/app rules that still redeclare the panel recipe
 * (`--border-subtle` + `--radius-lg` + `--surface-*`). Only these three files
 * are allowlisted by exact count; any new feature-layer panel redeclaration
 * fails immediately.
 */
export const SURFACE_ROLE_BASELINE = {
  "src/app/tour.css": 1,
  "src/features/library/instance-detail.css": 1,
  // The instance drawer (FX-14) is an opaque sheet for now; DL-06 moves it to the
  // glass "sheet" level in levels.ts, which removes this entry.
  "src/features/library/instance-detail-drawer.css": 1,
  "src/features/multiplayer/multiplayer.css": 3,
  // The primitive gallery is a test page that draws two stand-alone menu panels
  // (L-23 radius roles: lg for the container); it is not product UI.
  "src/test/primitive-gallery.css": 2,
};

function isFeatureRule(rule, relPath) {
  if (relPath.startsWith("src/features/")) return true;
  for (let owner = rule.parent; owner; owner = owner.parent) {
    if (owner.type === "atrule" && owner.name === "layer" && /(?:^|\.)features$/.test(owner.params)) {
      return true;
    }
  }
  return false;
}

const BORDER_PROP = /^border(?:-(?:top|right|bottom|left|inline|block)(?:-(?:start|end))?)?(?:-color)?$/;
const RADIUS_PROP = /^border(?:-(?:top|bottom)-(?:left|right)|-(?:start|end)-(?:start|end))?-radius$/;
const BACKGROUND_PROP = /^background(?:-color)?$/;

export function findPanelRecipeRedeclarations(css, relPath) {
  const sheet = parse(css, { from: relPath });
  const hits = [];
  sheet.walkRules((rule) => {
    if (!isFeatureRule(rule, relPath)) return;
    let hasBorderSubtle = false;
    let hasRadiusLg = false;
    let hasSurfaceBg = false;
    for (const node of rule.nodes ?? []) {
      if (node.type !== "decl") continue;
      if (BORDER_PROP.test(node.prop) && /var\(\s*--border-subtle\b/.test(node.value)) {
        hasBorderSubtle = true;
      }
      if (RADIUS_PROP.test(node.prop) && /var\(\s*--radius-lg\b/.test(node.value)) {
        hasRadiusLg = true;
      }
      if (BACKGROUND_PROP.test(node.prop) && /var\(\s*--surface-/.test(node.value)) {
        hasSurfaceBg = true;
      }
    }
    if (hasBorderSubtle && hasRadiusLg && hasSurfaceBg) {
      hits.push({
        line: rule.source?.start?.line ?? 0,
        selector: rule.selector.replace(/\s+/g, " ").trim(),
      });
    }
  });
  return hits;
}

function collectCssFiles(directory, rootDir) {
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const full = join(directory, entry.name);
    if (entry.isDirectory()) {
      files.push(...collectCssFiles(full, rootDir));
    } else if (entry.name.endsWith(".css")) {
      files.push({ full, rel: relative(rootDir, full).replaceAll("\\", "/") });
    }
  }
  return files;
}

export function scanSurfaceRoleGuard(rootDir = root, baseline = SURFACE_ROLE_BASELINE) {
  const files = collectCssFiles(join(rootDir, "src"), rootDir);
  const errors = [];
  const matches = {};
  for (const { full, rel } of files.sort((a, b) => a.rel.localeCompare(b.rel))) {
    const hits = findPanelRecipeRedeclarations(readFileSync(full, "utf8"), rel);
    if (!hits.length) continue;
    matches[rel] = hits.length;
    const allowed = baseline[rel] ?? 0;
    if (hits.length > allowed) {
      const details = hits.map((hit) => `${rel}:${hit.line}: ${hit.selector}`).join("\n  ");
      errors.push(`${rel}: ${hits.length} feature panel redeclaration(s) exceed allowlist ${allowed}; compose .vx-panel instead:\n  ${details}`);
    }
  }
  return {
    scannedFiles: files.length,
    errors,
    matches,
  };
}

test("findPanelRecipeRedeclarations flags feature rules declaring border-subtle, radius-lg, and surface-*", () => {
  const panelCss = `
    .vx-custom-panel {
      border: 1px solid var(--border-subtle);
      border-radius: var(--radius-lg);
      background: var(--surface-panel);
    }
  `;
  assert.deepEqual(findPanelRecipeRedeclarations(panelCss, "src/features/demo/demo.css"), [
    { line: 2, selector: ".vx-custom-panel" },
  ]);
  assert.deepEqual(
    findPanelRecipeRedeclarations(`@layer features { ${panelCss} }`, "src/app/custom.css"),
    [{ line: 2, selector: ".vx-custom-panel" }],
  );
  assert.deepEqual(
    findPanelRecipeRedeclarations(`@layer primitives { ${panelCss} }`, "src/design/surfaces.css"),
    [],
  );
  assert.deepEqual(
    findPanelRecipeRedeclarations(
      `.vx-card-like { border: 1px solid var(--border-subtle); border-radius: var(--radius-md); background: var(--surface-card); }`,
      "src/features/demo/demo.css",
    ),
    [],
  );
});

test("scanSurfaceRoleGuard enforces per-file allowlist counts", () => {
  const sandbox = mkdtempSync(join(tmpdir(), "vx-surface-role-"));
  try {
    mkdirSync(join(sandbox, "src/app"), { recursive: true });
    mkdirSync(join(sandbox, "src/features/demo"), { recursive: true });
    const rule = `.a { border: 1px solid var(--border-subtle); border-radius: var(--radius-lg); background: var(--surface-panel); }`;
    writeFileSync(join(sandbox, "src/app/tour.css"), `@layer features { ${rule} }`);
    assert.deepEqual(scanSurfaceRoleGuard(sandbox, { "src/app/tour.css": 1 }).errors, []);

    writeFileSync(join(sandbox, "src/features/demo/new.css"), rule);
    const bad = scanSurfaceRoleGuard(sandbox, { "src/app/tour.css": 1 });
    assert.equal(bad.errors.length, 1);
    assert.match(bad.errors[0], /src\/features\/demo\/new\.css/);
  } finally {
    rmSync(sandbox, { recursive: true, force: true });
  }
});

test("src/ has no un-allowlisted feature-layer panel redeclarations", () => {
  const result = scanSurfaceRoleGuard(root);
  assert.ok(result.scannedFiles > 20, `expected src/ stylesheets, found ${result.scannedFiles}`);
  assert.deepEqual(result.matches, SURFACE_ROLE_BASELINE);
  assert.deepEqual(result.errors, [], result.errors.join("\n"));
});
