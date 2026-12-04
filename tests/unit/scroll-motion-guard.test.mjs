// WP-FX4 guard: scroll-driven motion is a Full-tier effect only.
//
// The app's reduced-motion rules live in CSS, so a browser test is the only
// place the result can be observed. This static guard keeps the two easy
// regressions out of review: an animation that escapes its feature query, and
// a motion/state override that falls into the wrong cascade layer or is
// missing for one of the degraded tiers.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parse } from "postcss";

const read = (file) => readFileSync(new URL(`../../${file}`, import.meta.url), "utf8");
const srcRoot = fileURLToPath(new URL("../../src/", import.meta.url));

function stylesheets(directory = srcRoot) {
  return readdirSync(directory, { withFileTypes: true }).flatMap(entry => {
    const target = join(directory, entry.name);
    return entry.isDirectory() ? stylesheets(target) : entry.name.endsWith(".css") ? [target] : [];
  });
}

function ancestors(node) {
  const chain = [];
  for (let parent = node.parent; parent && parent.type !== "root"; parent = parent.parent) chain.push(parent);
  return chain;
}

function insideAtRule(rule, name, matches) {
  return ancestors(rule).some(parent =>
    parent.type === "atrule" && parent.name === name && matches(parent.params));
}

function insideLayer(rule, layer) {
  return ancestors(rule).some(parent =>
    parent.type === "atrule" && parent.name === "layer"
    && parent.params.split(",").some(name => name.trim() === layer));
}

function rulesFor(css, selector) {
  const found = [];
  parse(css, { from: "guard.css" }).walkRules(rule => {
    if (!rule.selectors?.some(value => value.trim() === selector)) return;
    const declarations = new Map();
    for (const node of rule.nodes ?? []) {
      if (node.type === "decl") declarations.set(node.prop, node.value);
    }
    found.push({ rule, selector: rule.selector, declarations });
  });
  return found;
}

function findAnimatedRule(css, selector) {
  const rules = rulesFor(css, selector).filter(({ declarations }) =>
    declarations.has("animation-timeline")
    || (declarations.has("animation") && declarations.get("animation") !== "none"));
  assert.equal(rules.length, 1, `${selector}: expected exactly one scroll-driven animation rule`);
  return rules[0];
}

function assertInsideSupport(rule, timeline) {
  assert.ok(
    insideAtRule(rule, "supports", params => params.includes(`animation-timeline: ${timeline}`)),
    `animation must sit inside @supports (animation-timeline: ${timeline})`,
  );
}

function assertReducedMotionOff(css, selector, offSelector = selector) {
  const states = [
    '[data-reduced-motion="true"]',
    '[data-reduced-transparency="true"]',
    '[data-high-contrast="true"]',
    '[data-effects="lite"]',
  ];
  for (const state of states) {
    const off = rulesFor(css, `${state} ${offSelector}`).filter(({ declarations }) =>
      (declarations.get("animation") ?? "").split(/\s+/).includes("none"));
    assert.ok(
      off.some(({ rule }) => insideLayer(rule, "overrides")),
      `${selector}: ${state} must set animation: none in @layer overrides`,
    );
  }
  const media = [];
  parse(css, { from: "guard.css" }).walkAtRules("media", atRule => {
    if (atRule.params.includes("prefers-reduced-motion: reduce")) media.push(...atRule.nodes.filter(node => node.type === "rule"));
  });
  assert.ok(
    media.some(rule => insideLayer(rule, "overrides")
      && rule.selectors.some(value => value.trim() === offSelector)
      && rule.nodes.some(node => node.type === "decl" && node.prop === "animation"
        && node.value.split(/\s+/).includes("none"))),
    `${selector}: @media (prefers-reduced-motion: reduce) must set animation: none`,
  );
}

function keyframeProperties(css, name) {
  const properties = new Set();
  parse(css, { from: "guard.css" }).walkAtRules("keyframes", atRule => {
    if (atRule.params.trim() !== name) return;
    atRule.walkDecls(declaration => properties.add(declaration.prop));
  });
  return properties;
}

function keyframeDeclarations(css, name, frame) {
  const declarations = new Map();
  parse(css, { from: "guard.css" }).walkAtRules("keyframes", atRule => {
    if (atRule.params.trim() !== name) return;
    atRule.walkRules(rule => {
      if (rule.selector.trim() !== frame) return;
      for (const node of rule.nodes ?? []) if (node.type === "decl") declarations.set(node.prop, node.value);
    });
  });
  return declarations;
}

test("the page header no longer leaves with the scroll", () => {
  const css = read("src/design/surfaces.css");
  const selector = ".vx-page-shell:not(.vx-library-page) > .vx-page-header";
  assert.equal(rulesFor(css, selector).length, 0);
  parse(css, { from: "guard.css" }).walkRules(rule => {
    assert.ok(
      !rule.nodes?.some(node => node.type === "decl" && node.prop === "animation-timeline"),
      `${rule.selector} must not declare animation-timeline`,
    );
  });
  assert.deepEqual([...keyframeProperties(css, "vx-page-header-leave")], []);
  assert.doesNotMatch(css, /@keyframes\s+vx-page-header-leave\b/);
});

test("the lattice hairline is a sticky, non-interactive scroll timeline", () => {
  const css = read("src/app/shell.css");
  const base = rulesFor(css, ".vx-app-main::before");
  const line = base.find(({ declarations }) => declarations.get("content") === '""');
  assert.ok(line, "the hairline needs a base rule with content");
  assert.equal(line.declarations.get("position"), "sticky");
  assert.equal(line.declarations.get("pointer-events"), "none");
  assert.ok(!line.declarations.has("animation"), "the base rule must not animate without @supports");

  const animated = findAnimatedRule(css, ".vx-app-main::before");
  assertInsideSupport(animated.rule, "scroll()");
  assert.equal(animated.declarations.get("animation-timeline"), "scroll(nearest block)");
  assertReducedMotionOff(css, ".vx-app-main::before");
  assert.deepEqual([...keyframeProperties(css, "vx-lattice-line-in")].sort(), ["opacity", "transform"]);
});

test("card entrances use a bounded, non-fading view timeline", () => {
  const files = [
    "src/features/discover/discover.css",
    "src/features/downloads/downloads.css",
    "src/features/settings/settings.css",
  ];
  const animated = [];
  for (const file of files) {
    const css = read(file);
    parse(css, { from: "guard.css" }).walkRules(rule => {
      if (rule.nodes?.some(node => node.type === "decl" && node.prop === "animation-timeline")) {
        animated.push({ file, rule });
      }
    });
  }

  // FX-06 restores the downloads entrance; discover/settings are FX-04's.
  const downloads = animated.filter(entry => entry.file.endsWith("downloads.css"));
  assert.equal(downloads.length, 1, "downloads.css must restore exactly one card entrance");
  for (const { file, rule } of animated) {
    assertInsideSupport(rule, "view()");
    assert.ok(
      rule.selectors.every(selector => selector.includes(":nth-child(-n + 60)")),
      `${file}: the entrance must cap at :nth-child(-n + 60)`,
    );
  }

  const css = read("src/features/downloads/downloads.css");
  assertReducedMotionOff(css, ".vx-task-row", ".vx-task-row");
  assert.deepEqual([...keyframeProperties(css, "vx-download-row-enter")].sort(), ["opacity", "transform"]);
  const from = keyframeDeclarations(css, "vx-download-row-enter", "from");
  const start = /^calc\(\s*1\s*-\s*([\d.]+)\s*\)$/.exec(from.get("opacity") ?? "");
  assert.ok(start, "the entrance must express its start opacity as calc(1 - x)");
  assert.ok(1 - Number(start[1]) >= 0.9, "the entrance must start at 0.9 or higher");
  assert.equal(from.get("transform"), "translateY(var(--space-2))");
  const to = keyframeDeclarations(css, "vx-download-row-enter", "to");
  assert.equal(to.get("opacity"), "1");
  assert.equal(to.get("transform"), "none");
});

test("no stylesheet outside the three owned files keeps a dead data-motion=static selector", () => {
  const owned = new Set(["error-surface.css", "latency-radar.css", "skin-pedestal.css"]);
  const offenders = stylesheets()
    .filter(file => !owned.has(file.split(/[\\/]/).at(-1)))
    .filter(file => readFileSync(file, "utf8").includes('data-motion="static"'))
    .map(file => file.replace(srcRoot, "src/"));
  assert.deepEqual(offenders, []);
});
