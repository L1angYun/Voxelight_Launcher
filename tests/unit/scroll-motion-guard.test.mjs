// WP-FX4 / P10 guard: scroll-driven motion is a Full-tier effect only.
//
// The app's reduced-motion rules live in CSS, so a browser test is the only
// place the result can be observed. This static guard keeps the measurable
// regressions out of review: a header or card that fades below the contrast
// floor, an uncapped view timeline, a bottom edge that dims the last controls,
// an animation that escapes its feature query, or a motion override that falls
// into the wrong cascade layer or is missing for one of the degraded tiers.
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

function keyframeValues(css, name, property) {
  const values = [];
  parse(css, { from: "guard.css" }).walkAtRules("keyframes", atRule => {
    if (atRule.params.trim() !== name) return;
    atRule.walkDecls(property, declaration => values.push(declaration.value.trim()));
  });
  return values;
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

function customProperty(css, name) {
  let value;
  parse(css, { from: "guard.css" }).walkDecls(name, declaration => { value = declaration.value.trim(); });
  return value;
}

function opacityValue(css, value) {
  const direct = /^\+?(\d*\.?\d+)$/.exec(value.trim());
  if (direct) return Number(direct[1]);
  const reference = /^var\((--opacity-[\w-]+)\)$/.exec(value.trim());
  assert.ok(reference, `opacity must be a number or a --opacity-* token (${value})`);
  const declared = customProperty(css, reference[1]);
  assert.ok(declared, `${reference[1]} must be declared`);
  const number = /^\+?(\d*\.?\d+)$/.exec(declared);
  assert.ok(number, `${reference[1]} must resolve to a number (${declared})`);
  return Number(number[1]);
}

function hasHiddenRule(css, selector, { layer = "overrides" } = {}) {
  return rulesFor(css, selector).some(({ rule, declarations }) =>
    declarations.get("display") === "none"
    && (declarations.get("animation") ?? "").split(/\s+/).includes("none")
    && (!layer || insideLayer(rule, layer)));
}

function assertMediaHidden(css, query, selector) {
  let found = false;
  parse(css, { from: "guard.css" }).walkAtRules("media", atRule => {
    if (!atRule.params.includes(query)) return;
    atRule.walkRules(rule => {
      if (!rule.selectors?.some(value => value.trim() === selector)) return;
      if (!insideLayer(rule, "overrides")) return;
      const declarations = new Map(rule.nodes.filter(node => node.type === "decl").map(node => [node.prop, node.value]));
      if (declarations.get("display") === "none"
        && (declarations.get("animation") ?? "").split(/\s+/).includes("none")) found = true;
    });
  });
  assert.ok(found, `${selector}: ${query} must hide the effect and remove its animation in @layer overrides`);
}

function assertMediaAnimationOff(css, query, selector) {
  let found = false;
  parse(css, { from: "guard.css" }).walkAtRules("media", atRule => {
    if (!atRule.params.includes(query)) return;
    atRule.walkRules(rule => {
      if (!rule.selectors?.some(value => value.trim() === selector)) return;
      if (!insideLayer(rule, "overrides")) return;
      if (rule.nodes.some(node => node.type === "decl" && node.prop === "animation"
        && node.value.split(/\s+/).includes("none"))) found = true;
    });
  });
  assert.ok(found, `${selector}: ${query} must set animation: none in @layer overrides`);
}

const headerSelector = ".vx-page-shell:not(.vx-library-page) > .vx-page-header";

test("the page header compresses safely instead of leaving with the scroll", () => {
  const css = read("src/design/surfaces.css");
  const animated = findAnimatedRule(css, headerSelector);
  assertInsideSupport(animated.rule, "scroll()");
  assert.equal(animated.declarations.get("animation-timeline"), "scroll(nearest block)");
  assert.match(animated.declarations.get("animation-range") ?? "", /0px\s+calc\(var\(--space-8\) \* 1\.875\)/);
  assert.deepEqual([...keyframeProperties(css, "vx-page-header-compress")].sort(), ["opacity", "transform"]);

  const floor = Math.min(...keyframeValues(css, "vx-page-header-compress", "opacity")
    .map(value => opacityValue(css, value)));
  assert.ok(floor >= 0.85, `header opacity floor ${floor} must be >= 0.85`);
  assert.ok(floor > 0, "the header must never disappear");
  assert.match(
    keyframeValues(css, "vx-page-header-compress", "transform").join(" "),
    /translateY\(calc\(var\(--space-1\) \* -1\)\)/,
    "the header may only translate upward by 4 px",
  );
  assertReducedMotionOff(css, headerSelector);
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

test("discover and settings restore a bounded, safe card-entry timeline", () => {
  // Settings groups condense gently; Discover rows reveal across their whole
  // entry (owner, 2026-12-10: every row should visibly arrive while scrolling).
  const cases = [
    ["src/features/discover/discover.css", ".vx-project-grid > .vx-project-card:nth-child(-n + 60)", "vx-discover-card-enter", ".vx-project-card",
      { range: /entry 0% entry 100%/, floor: "var(--opacity-row-reveal)", min: 0.25, shift: ["translateY(var(--space-5))", "scale(.96)"] }],
    ["src/features/settings/settings.css", ".vx-settings-group:nth-child(-n + 60)", "vx-settings-group-enter", ".vx-settings-group",
      { range: /entry 0% entry 22%/, floor: "var(--opacity-card-entry)", min: 0.9, shift: ["translateY(var(--space-2))", "scale(.992)"] }],
  ];
  for (const [file, selector, keyframe, offSelector, expected] of cases) {
    const css = read(file);
    const animated = findAnimatedRule(css, selector);
    assertInsideSupport(animated.rule, "view()");
    assert.equal(animated.declarations.get("animation-timeline"), "view()");
    assert.match(animated.declarations.get("animation-range") ?? "", expected.range);
    assert.match(selector, /:nth-child\(-n \+ 60\)/, `${file} must cap the view timelines at 60 cards`);
    parse(css, { from: "guard.css" }).walkDecls("animation-timeline", declaration => {
      if (declaration.value.trim() !== "view()") return;
      assert.match(
        declaration.parent.selector,
        /:nth-child\(-n \+ 60\)/,
        `${file}: every view() timeline must be capped at 60 cards`,
      );
    });
    assert.deepEqual([...keyframeProperties(css, keyframe)].sort(), ["opacity", "transform"]);

    const entryFloor = opacityValue(read("src/design/surfaces.css"), expected.floor);
    assert.ok(entryFloor >= expected.min, `${file}: card entry opacity ${entryFloor} must be >= ${expected.min}`);
    const opacities = keyframeValues(css, keyframe, "opacity");
    assert.ok(opacities.includes(expected.floor), `${file}: card entry must use ${expected.floor}`);
    assert.ok(opacities.includes("1"), `${file}: card entry must settle at full opacity`);

    const transforms = keyframeValues(css, keyframe, "transform");
    assert.ok(
      transforms.some(value => expected.shift.every(part => value.includes(part))),
      `${file}: card entry must start at ${expected.shift.join(" ")}`,
    );
    assert.ok(transforms.some(value => value.trim() === "none"), `${file}: card entry must settle at none`);

    assertReducedMotionOff(css, selector, offSelector);
    assertMediaAnimationOff(css, "prefers-reduced-transparency: reduce", offSelector);
    assertMediaAnimationOff(css, "forced-colors: active", offSelector);
  }
});

test("downloads restores one bounded, non-fading card entrance", () => {
  const css = read("src/features/downloads/downloads.css");
  const animated = [];
  parse(css, { from: "guard.css" }).walkRules(rule => {
    if (rule.nodes?.some(node => node.type === "decl" && node.prop === "animation-timeline")) animated.push(rule);
  });
  assert.equal(animated.length, 1, "downloads.css must restore exactly one card entrance");
  for (const rule of animated) {
    assertInsideSupport(rule, "view()");
    assert.ok(
      rule.selectors.every(selector => selector.includes(":nth-child(-n + 60)")),
      "downloads.css: the entrance must cap at :nth-child(-n + 60)",
    );
  }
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

test("the bottom scroll edge fades out before it can dim the last row", () => {
  const css = read("src/app/shell.css");
  const base = rulesFor(css, ".vx-app-main::after");
  const edge = base.find(({ declarations }) =>
    declarations.get("content") === '""' && declarations.get("position") === "sticky");
  assert.ok(edge, "the bottom edge needs a sticky base rule with content");
  assert.equal(edge.declarations.get("height"), "var(--space-5)");
  assert.equal(edge.declarations.get("pointer-events"), "none");
  // A soft fade only: a dotted hairline above the content read as a stray line.
  assert.match(edge.declarations.get("background-image") ?? "", /^linear-gradient\(to top, var\(--world-ink\), transparent\)$/);
  assert.doesNotMatch(edge.declarations.get("background-image") ?? "", /lattice-dot-color|radial-gradient/);

  const animated = findAnimatedRule(css, ".vx-app-main::after");
  assertInsideSupport(animated.rule, "scroll()");
  assert.match(animated.declarations.get("animation-range") ?? "", /calc\(100% - var\(--space-7\)\) 100%/);
  assert.deepEqual([...keyframeProperties(css, "vx-bottom-edge-out")], ["opacity"]);

  const values = keyframeValues(css, "vx-bottom-edge-out", "opacity");
  assert.ok(values.includes("var(--opacity-decor-strong)"), "the edge must start from the strong decor opacity");
  assert.ok(values.includes("0"), "the edge must reach opacity 0 at the bottom");

  assert.ok(hasHiddenRule(css, '.vx-app-main[data-current-page="home"]::after', { layer: null }),
    "the home stage must not show the reading-plane edge");
  for (const state of [
    '[data-reduced-motion="true"]',
    '[data-reduced-transparency="true"]',
    '[data-high-contrast="true"]',
    '[data-effects="lite"]',
  ]) {
    assert.ok(hasHiddenRule(css, `${state} .vx-app-main::after`),
      `${state} must hide the bottom edge and its animation in @layer overrides`);
  }
  assertMediaHidden(css, "prefers-reduced-motion: reduce", ".vx-app-main::after");
  assertMediaHidden(css, "prefers-reduced-transparency: reduce", ".vx-app-main::after");
  assertMediaHidden(css, "forced-colors: active", ".vx-app-main::after");
});

test("every scroll timeline stays inside its feature query and a declared layer", () => {
  for (const file of stylesheets()) {
    parse(readFileSync(file, "utf8"), { from: file }).walkDecls("animation-timeline", declaration => {
      const rule = declaration.parent;
      const timeline = declaration.value.trim();
      const feature = timeline.startsWith("view") ? "view()" : "scroll()";
      assert.ok(
        insideAtRule(rule, "supports", params => params.includes(`animation-timeline: ${feature}`)),
        `${file}: animation-timeline ${timeline} must sit inside @supports (animation-timeline: ${feature})`,
      );
      assert.ok(
        ancestors(rule).some(parent => parent.type === "atrule" && parent.name === "layer"),
        `${file}: animation-timeline must stay inside a declared @layer`,
      );
    });
  }
});

test("stylesheets stay inside the five declared cascade layers", () => {
  const allowed = new Set(["tokens", "base", "primitives", "features", "overrides"]);
  for (const file of stylesheets()) {
    parse(readFileSync(file, "utf8"), { from: file }).walkAtRules("layer", atRule => {
      for (const entry of atRule.params.split(",")) {
        const name = entry.trim();
        if (!name) continue;
        assert.ok(allowed.has(name), `${file}: undeclared cascade layer ${name}`);
      }
    });
  }
});

test("no stylesheet keeps a dead data-motion=static selector", () => {
  const offenders = stylesheets()
    .filter(file => readFileSync(file, "utf8").includes('data-motion="static"'))
    .map(file => file.replace(srcRoot, "src/"));
  assert.deepEqual(offenders, []);
});
