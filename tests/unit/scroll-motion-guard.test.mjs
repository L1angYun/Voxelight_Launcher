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

test("discover, downloads and settings no longer fade cards in with a view timeline", () => {
  for (const file of [
    "src/features/discover/discover.css",
    "src/features/downloads/downloads.css",
    "src/features/settings/settings.css",
  ]) {
    const css = read(file);
    assert.ok(!css.includes("animation-timeline"), `${file} must not declare animation-timeline`);
    assert.ok(!css.includes("view()"), `${file} must not use a view() timeline`);
  }
});

test("no stylesheet outside the three owned files keeps a dead data-motion=static selector", () => {
  const owned = new Set(["error-surface.css", "latency-radar.css", "skin-pedestal.css"]);
  const offenders = stylesheets()
    .filter(file => !owned.has(file.split(/[\\/]/).at(-1)))
    .filter(file => readFileSync(file, "utf8").includes('data-motion="static"'))
    .map(file => file.replace(srcRoot, "src/"));
  assert.deepEqual(offenders, []);
});
