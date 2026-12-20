import test from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { inspectStylesheet, compareSpacingBudget, compareMotionTierBaseline, compareFontSizeBaseline, repeatedSelectorLists,
  alwaysDefinedTokens, definedTokenFallbacks, tokenConsumers, mirroredTokenReaders, inlineStyleErrors, inspectDesign } from "../../scripts/check-design-tokens.mjs";

const inspect = (css, filename = "src/features/demo.css") => inspectStylesheet(css, filename);
const has = (result, fragment) => result.errors.some(error => error.includes(fragment));

test("inline JSX styles cannot reintroduce literal colours, spacing or radii", () => {
  const filename = "setup/src/steps/WelcomeStep.tsx";
  const errors = inlineStyleErrors('const el = <Scale style={{ marginRight: 4, gap: "2px", borderRadius: 6, color: "#fff" }} />;', filename);
  assert.equal(errors.length, 4);
  for (const prop of ["marginRight", "gap", "borderRadius", "color"])
    assert.ok(errors.some(error => error.includes(filename + ":1:") && error.includes(prop)), prop);
  const allowed = 'const el = <div style={{ padding: 0, gap: "var(--space-half)", borderRadius: "50%", color: tint }} />;';
  assert.deepEqual(inlineStyleErrors(allowed, filename), []);
  assert.deepEqual(inlineStyleErrors("// <div style={{ padding: 12 }} />", filename), []);
});

test("R1 panel curves keep the full six–twelve–sixteen–pill scale", () => {
  assert.deepEqual(inspect(":root { --radius-sm: 6px; --radius-md: 12px; --radius-lg: 16px; --radius-pill: 999px; }", "src/design/tokens.css").errors, []);
  for (const declaration of ["--radius-lg: 12px", "--radius-md: 10px", "--radius-sm: 4px"])
    assert(has(inspect(`:root { ${declaration}; }`, "src/design/tokens.css"), declaration.split(":")[0]), declaration);
});

test("R2 radii use tokens or the documented concentric formula", () => {
  assert.deepEqual(inspect(".a { border-radius: var(--radius-lg); } .b { border-radius: 0; } .c { border-radius: 50%; } .d { border-radius: calc(var(--radius-xl) - var(--space-2)); } .e { border-radius: 0 0 var(--radius-lg) var(--radius-lg); }").errors, []);
  assert(has(inspect(".card { border-radius: calc(var(--radius-lg) - 2px); }"), "radius must use a token"));
  assert(has(inspect(".card { border-radius: inherit; }"), "radius must use a token"));
});

test("R3 font sizes use the five text steps; font shorthand delegates to type tokens", () => {
  assert.deepEqual(inspect(".a { font-size: var(--text-caption); } .b { font-size: var(--text-heading); } .c { font: var(--type-body); } .d { font: inherit; }").errors, []);
  for (const value of ["14px", "0.9rem", "90%", "var(--text-emblem-small)"])
    assert(has(inspect(`.a { font-size: ${value}; }`), "font-size must use a text token"), value);
  assert(has(inspect(".a { font: 600 14px/1.6 var(--font-ui); }"), "font shorthand must use a text token"));
  assert(has(inspect(".a { font: var(--weight-regular) var(--text-body)/1.6 var(--font-ui); }"), "font shorthand must use an --lh-* line-height step"));
  assert.deepEqual(inspect(".a { font: var(--weight-regular) var(--text-body)/var(--lh-body) var(--font-ui); }").errors, []);
  // DL-01: the ratio leadings are gone; a shorthand takes an integer pixel step.
  assert(has(inspect(".a { font: var(--weight-regular) var(--text-body)/var(--leading-body) var(--font-ui); }"), "--lh-* line-height step"));
});

test("R4—R6 line height, tracking and weight are tokenised", () => {
  assert.deepEqual(inspect(".a { line-height: var(--lh-body); letter-spacing: var(--tracking-caps); font-weight: var(--weight-strong); } .b { line-height: inherit; letter-spacing: 0; }").errors, []);
  assert(has(inspect(".a { line-height: 1.6; }"), "line-height"));
  // DL-01: line heights are integer pixel steps; a ratio token no longer passes.
  for (const value of ["var(--leading-body)", "var(--leading-snug)", "22px", "normal"])
    assert(has(inspect(`.a { line-height: ${value}; }`), "--lh-* line-height step"), value);
  assert(has(inspect(".a { letter-spacing: .02em; }"), "letter-spacing"));
  assert(has(inspect(".a { font-weight: 600; }"), "font-weight"));
  assert.deepEqual(inspect("@font-face { font-family: Demo; font-weight: 400; }", "src/design/fonts.css").errors, []);
});

test("R7 spacing is counted and off-scale literals are rejected", () => {
  const scale = inspect(".a { padding: 8px 12px; }");
  assert.equal(scale.spacingPixels, 2);
  assert.deepEqual(scale.errors, []);
  assert(has(inspect(".a { gap: 10px; }"), "spacing literal is outside"));
  assert(has(inspect(".a { margin: 5px; }"), "spacing literal is outside"));
  // The sr-only helper's conventional -1px offset is the single documented
  // spacing exception and must not enter the baseline.
  const visuallyHidden = inspect(".sr-only { margin: -1px; }", "src/design/global.css");
  assert.deepEqual(visuallyHidden.errors, []);
  assert.equal(visuallyHidden.spacingPixels, 0);
});

test("R8 control heights only use control, row or check tokens", () => {
  assert.deepEqual(inspect(".vx-button { min-height: var(--control-md); } .vx-select__button { min-height: var(--row-md); } .vx-select__option { min-height: var(--row-lg); } .vx-floating-nav__item { min-height: var(--row-md); } .vx-selection > button { min-height: calc(var(--control-md) - var(--space-1) * 2); } input[type='checkbox'] { height: var(--check-size); } .vx-search input { block-size: 100%; }", "src/design/surfaces.css").errors, []);
  for (const css of [
    ".vx-button { height: 38px; }",
    ".vx-floating-nav__item { min-height: 44px; }",
    ".vx-select__option { min-height: var(--row-md, 44px); }",
    "input[type='color'] { block-size: 36px; }",
  ]) assert(has(inspect(css), "control height must use"), css);
  assert.deepEqual(inspect(".card { height: 123px; }").errors, []);
  const window = "@layer features { .vx-window-chrome__controls .vx-button { min-height: var(--control-sm); border-radius: var(--radius-pill); } }";
  assert.deepEqual(inspect(window, "src/app/shell.css").errors, []);
  assert(has(inspect("@layer features { .vx-window-chrome__controls .vx-button { min-height: 34px; } }", "src/app/shell.css"), "button geometry"));
});

test("R9 colour literals live only in tokens.css with the documented exceptions", () => {
  for (const value of ["#ffffff", "rgb(0 0 0 / .2)", "hsl(0 0% 0%)", "white"])
    assert(has(inspect(`.a { color: ${value}; }`), "colour literal outside tokens.css"), value);
  assert.deepEqual(inspect(":root { --text-primary: #efede9; }", "src/design/tokens.css").errors, []);
  assert.deepEqual(inspect(".a { color: var(--text-primary); background: transparent; border-color: currentColor; }").errors, []);
  assert(has(inspect(".a { --local-boundary: rgb(1 2 3 / .2); }"), "colour literal outside tokens.css"));
  assert.deepEqual(inspect("@media (forced-colors: active) { .a { color: CanvasText; background: Canvas; border-color: ButtonBorder; } }").errors, []);
  assert.deepEqual(inspect(".a { mask-image: linear-gradient(#000, transparent); }").errors, []);
});

test("R10 feature color-mix is limited to the documented vignette, ambient and identity palettes", () => {
  assert(has(inspect("@layer features { .card { color: color-mix(in srgb, var(--text-primary) 50%, transparent); } }", "src/app/demo.css"), "color-mix"));
  assert(has(inspect("@layer features { .card { --local-fill: color-mix(in srgb, var(--text-primary) 50%, transparent); } }", "src/app/demo.css"), "color-mix"));
  assert.deepEqual(inspect("@layer features { .vx-home::before { background: linear-gradient(color-mix(in srgb, var(--world-ink) 50%, transparent), transparent); } }", "src/features/home/home.css").errors, []);
  assert.deepEqual(inspect(".x { background: color-mix(in srgb, var(--world-ink) 40%, transparent); }", "src/app/home-background.css").errors, []);
  assert.deepEqual(inspect(".vx-instance-identity::before { background: color-mix(in srgb, var(--ambient-color-0) 40%, transparent); }", "src/visual/ambient/ambient.css").errors, []);
});

test("R11 shadows are composed from shadow, edge and border tokens", () => {
  for (const value of ["var(--shadow-3)", "none", "var(--edge-shade)", "inset 0 0 0 1px var(--border-subtle)", "inset 0 0 0 2px var(--warning)", "0 0 0 1px var(--accent-border)"])
    assert.deepEqual(inspect(`.a { box-shadow: ${value}; }`).errors, [], value);
  assert(has(inspect(".a { box-shadow: 0 2px 4px rgb(0 0 0 / .35); }"), "box-shadow must use"));
  assert(has(inspect(".a { box-shadow: var(--shadow-3, 0 0 0 1px black); }"), "box-shadow must use"));
});

test("R12—R14 z-index, opacity and motion use their token families", () => {
  assert.deepEqual(inspect(".a { z-index: var(--z-popover); } .b { z-index: 3; } .c { z-index: -1; }").errors, []);
  assert(has(inspect(".a { z-index: 60; }"), "z-index"));
  assert.deepEqual(inspect(".a { opacity: 0; } .b { opacity: 1; } .c { opacity: var(--opacity-disabled); } .d { opacity: var(--ambient-intensity); } .e { opacity: calc(var(--ambient-overlay-opacity) * var(--ambient-intensity)); }").errors, []);
  assert(has(inspect(".a { opacity: .5; }"), "opacity"));
  assert.deepEqual(inspect(".a { transition: opacity var(--duration-fast) var(--ease-out); } .b { animation: pulse var(--duration-fast) var(--ease-out); } .c { transition: opacity var(--section-duration) var(--ease-out); } .d { transition: none; } .e { transition-duration: 0s; }").errors, []);
  assert(has(inspect(".a { transition: opacity 120ms var(--ease-out); }"), "transition"));
  assert(has(inspect(".a { transition: opacity var(--duration-fast); }"), "transition must declare"));
  assert(has(inspect(".a { animation: pulse 1.5s linear; }"), "animation duration"));
  assert(has(inspect(".a { animation: pulse var(--duration-fast) ease-in-out; }"), "animation easing"));
  assert(has(inspect(".a { transition-timing-function: ease-in-out; }"), "motion easing"));
  assert(has(inspect(".a { animation-timing-function: cubic-bezier(.1, .2, .3, 1); }"), "motion easing"));
  assert.deepEqual(inspect(".a { transition-timing-function: var(--ease-out), linear; }").errors, []);
});

test("R15 retired aliases cannot be referenced or defined", () => {
  assert(has(inspect(".a { color: var(--text-sm); }"), "retired token"));
  assert(has(inspect(".a { color: var(--surface-solid); }"), "retired token"));
  assert(has(inspect(".a { --hairline: 1px solid red; }"), "retired token"));
  assert.deepEqual(inspect(".a { color: var(--text-body); }").errors, []);
});

test("R16 selected states use neutral fills and only the accent-ink check mark", () => {
  assert(has(inspect(".opt[aria-selected='true'] { color: var(--accent); }"), "R16"));
  assert(has(inspect(".opt[aria-checked='true'] { background: var(--accent-indicator); }"), "R16"));
  assert(has(inspect(".opt[data-selected='true'] { color: var(--accent-soft); }"), "R16"));
  assert.deepEqual(inspect(".opt[aria-selected='true'] { background: var(--fill-selected); } .opt[aria-selected='true'] > [data-selected-mark] { color: var(--accent-ink); }").errors, []);
});

test("legacy guard coverage: pixel-encoded custom properties, quoted content and selector lists", () => {
  const css = ":root { --space-13px: 13px; --radius-7: 7px; --text-29: 29px; } .row { padding: var(--space-13px); border-radius: var(--radius-7); font-size: var(--text-29); }";
  const result = inspect(css, "src/features/demo.css");
  for (const name of ["--space-13px", "--radius-7", "--text-29"])
    assert(result.errors.some(error => error.includes(name) && error.includes("pixel-encoded")), name);
  assert.deepEqual(inspect('.note::before { content: "--space-13px"; }').errors, []);
  assert.deepEqual(inspect('.note::before { content: "var(--space-13px)"; }').errors, []);
  assert(has(inspect(".row { gap: var(--gap, var(--space-13px)); }"), "--space-13px"));
  assert.deepEqual(compareSpacingBudget(0, 0), []);
  assert.equal(compareSpacingBudget(1, 0).length, 1);
  assert.equal(repeatedSelectorLists({ "grid.css": ".a,.b {color:red} .b,.a {color:blue}" }).length, 1);
  assert.equal(repeatedSelectorLists({ "grid.css": ".a {color:red}", "detail.css": ".a {color:blue}" }).length, 1);
  assert.equal(repeatedSelectorLists({ "grid.css": ".a {color:red} @media (forced-colors:active) {.a {color:CanvasText}}" }).length, 0);
});

test("spacing and the real token file retain their scale values", () => {
  assert.deepEqual(inspect(":root { --space-half: 2px; --space-1: 4px; --space-8: 64px; --radius-md: 12px; --text-body: 14px; }", "src/design/tokens.css").errors, []);
  assert(has(inspect(":root { --space-1: 13px; }", "src/design/tokens.css"), "--space-1"));
});

test("R17 the base layer holds element resets only, never .vx- component rules (DL-01)", () => {
  assert.deepEqual(inspect("@layer base { button { cursor: pointer; } .sr-only { margin: -1px; } :focus-visible { outline: var(--focus-ring); } }", "src/design/global.css").errors, []);
  for (const css of [
    "@layer base { .vx-dialog__header h2 { font: var(--type-title); } }",
    "@layer base { .vx-button, button { cursor: pointer; } }",
    "@layer base { @media (forced-colors: active) { .vx-toast { border-color: CanvasText; } } }",
  ]) assert(has(inspect(css, "src/design/global.css"), "not @layer base"), css);
  assert.deepEqual(inspect("@layer primitives { .vx-dialog .vx-dialog__header h2 { font: var(--type-title); } }", "src/design/overlays.css").errors, []);
  assert.deepEqual(inspect("@layer overrides { @media (forced-colors: active) { .vx-button { border-color: ButtonBorder; } } }", "src/design/global.css").errors, []);
});

test("R18 motion-tier overrides outside tokens.css are reported against a baseline (DL-01)", () => {
  const blocks = (css, filename = "src/features/demo.css") => inspectStylesheet(css, filename).motionOverrides;
  assert.equal(blocks('[data-reduced-motion="true"] .a { transition: none; }').length, 1);
  assert.equal(blocks("[data-reduced-motion='true'] .a, [data-effects=\"lite\"] .a { transition-duration: 0s; will-change: auto; }").length, 1);
  assert.equal(blocks('.vx-home[data-motion-tier="none"] .a { animation: none !important; }').length, 1);
  assert.equal(blocks('[data-high-contrast="true"] .a { animation: none; }').length, 1);
  // Positive tiers, mixed declarations and the tier tokens themselves are not duplicates.
  assert.deepEqual(blocks('[data-effects="full"] .a { transition: transform var(--duration-fast) var(--ease-out); }'), []);
  assert.deepEqual(blocks('.a[data-returning="true"]:not([data-motion-tier="none"]) .b { animation: reveal var(--duration-fast) var(--ease-out); }'), []);
  assert.deepEqual(blocks('[data-reduced-motion="true"] .a { display: none; animation: none; }'), []);
  assert.deepEqual(blocks(':root[data-motion-tier="none"] { --duration-fast: 0s; transition: none; }', "src/design/tokens.css"), []);
  // A scroll timeline keeps its explicit animation: none.
  const scroll = "@supports (animation-timeline: view()) { .list > .row:nth-child(-n + 60) { animation: enter linear both; animation-timeline: view(); } } [data-reduced-motion=\"true\"] .row { animation: none; }";
  assert.deepEqual(blocks(scroll), []);
  assert.equal(blocks(scroll.replace("animation: none;", "transition: none;")).length, 1);
  // Report mode: the recorded blocks pass, a new one fails.
  const found = { "src/features/demo.css": ["src/features/demo.css:1: a", "src/features/demo.css:2: b"] };
  assert.deepEqual(compareMotionTierBaseline(found, { "src/features/demo.css": 2 }), []);
  assert.deepEqual(compareMotionTierBaseline({}, { "src/features/demo.css": 2 }), []);
  assert.equal(compareMotionTierBaseline(found, { "src/features/demo.css": 1 }).length, 1);
  assert.equal(compareMotionTierBaseline(found, {}).length, 1);
});

test("R4 and R11 accept the integer line-height steps and the focus halo composition (DL-01)", () => {
  assert.deepEqual(inspect(".a { line-height: var(--lh-caption); } .b { font: var(--weight-strong) var(--text-subhead)/var(--lh-subhead) var(--font-ui); }").errors, []);
  assert(has(inspect(".a { line-height: 20px; }"), "line-height"));
  for (const value of ["var(--focus-halo-active)", "var(--button-shadow), var(--focus-halo-active, var(--shadow-none))", "var(--field-focus), var(--focus-halo-active, var(--shadow-none))"])
    assert.deepEqual(inspect(`.a { box-shadow: ${value}; }`).errors, [], value);
  assert(has(inspect(".a { box-shadow: var(--focus-halo-active, 0 0 0 4px black); }"), "box-shadow must use"));
});
test("R19 font-size pairs with a line height in the same rule, reported against a baseline (DL-01)", () => {
  const rules = (css, filename = "src/features/demo.css") => inspectStylesheet(css, filename).unpairedFontSizes;
  assert.equal(rules(".a { font-size: var(--text-caption); }").length, 1);
  assert.match(rules(".a, .b { color: red; font-size: var(--text-caption); }")[0], /demo\.css:1: \.a, \.b$/);
  // font: inherit takes the parent's pixel line height with the new size, so it does not pair.
  assert.equal(rules(".a { font: inherit; font-size: var(--text-caption); }").length, 1);
  // A line height elsewhere does not count: the pairing is per rule.
  assert.equal(rules(".a { line-height: var(--lh-caption); } .a { font-size: var(--text-caption); }").length, 1);
  assert.equal(rules("@media (max-width: 900px) { .a { font-size: var(--text-caption); } }").length, 1);
  for (const css of [
    ".a { font-size: var(--text-caption); line-height: var(--lh-caption); }",
    ".a { line-height: var(--lh-caption); font-size: var(--text-caption); }",
    ".a { font: var(--type-body); font-size: var(--text-caption); }",
    ".a { font: var(--weight-strong) var(--text-subhead)/var(--lh-subhead) var(--font-ui); font-size: var(--text-title); }",
    ".a { font: var(--type-meta); }",
    ".a { line-height: var(--lh-body); }",
    "@keyframes grow { from { font-size: var(--text-caption); } to { font-size: var(--text-body); } }",
  ]) assert.deepEqual(rules(css), [], css);
  // Report mode: the recorded rules pass, a new one fails with R19.
  const found = { "src/features/demo.css": ["src/features/demo.css:1: .a", "src/features/demo.css:2: .b"] };
  assert.deepEqual(compareFontSizeBaseline(found, { "src/features/demo.css": 2 }), []);
  assert.deepEqual(compareFontSizeBaseline({}, { "src/features/demo.css": 2 }), []);
  const errors = compareFontSizeBaseline(found, { "src/features/demo.css": 1 });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /R19/);
  assert.match(errors[0], /demo\.css:2: \.b/);
  assert.equal(compareFontSizeBaseline(found).length, 1);
  // The report never turns into an error on its own.
  assert.deepEqual(inspect(".a { font-size: var(--text-caption); }").errors, []);
});

const ruleErrors = (result, rule) => result.errors.filter(error => error.includes(`(${rule})`));

test("R20 one declaration per property and per token for a selector (DL-01)", () => {
  assert.equal(ruleErrors(inspect(".a { color: var(--text-primary); color: var(--text-secondary); }"), "R20").length, 1);
  assert.equal(ruleErrors(inspect(":root { --a: 1px; } :root { --a: 2px; }", "src/design/tokens.css"), "R20").length, 1);
  assert.equal(ruleErrors(inspect('@layer tokens { [data-theme="light"] { --a: 1; } } @layer tokens { [data-theme="light"] { --a: 2; } }', "src/design/tokens.css"), "R20").length, 1);
  assert.equal(ruleErrors(inspect(":root, .b { --a: 1; } .b { --a: 2; }", "src/design/tokens.css"), "R20").length, 1);
  // Another theme, condition or selector is its own declaration, and ordinary properties may cascade.
  for (const css of [
    ':root { --a: 1px; } [data-theme="light"] { --a: 2px; }',
    ":root { --a: 1px; } @media (max-width: 1179px) { :root { --a: 2px; } }",
    ":root { --a: 1px; } @supports (width: round(1px, 1px)) { :root { --a: 2px; } }",
    ":root { --a: 1px; } :root[data-motion-tier=\"none\"] { --a: 0s; }",
    "html, body { min-height: 100%; } body { min-height: 100vh; }",
    "@keyframes k { from { opacity: 0; } to { opacity: 1; } }",
  ]) assert.deepEqual(ruleErrors(inspect(css, "src/design/tokens.css"), "R20"), [], css);
});

test("R21 a token tokens.css always defines takes no var() fallback (DL-01)", () => {
  const defined = alwaysDefinedTokens('@layer tokens { :root { --a: 1px; --b: 2px; } [data-theme="light"] { --c: 3px; } @media (max-width: 9px) { :root { --d: 4px; } } }');
  assert.deepEqual([...defined].sort(), ["--a", "--b"]);
  const check = css => ruleErrors(inspectStylesheet(css, "src/features/demo.css", { definedTokens: defined }), "R21");
  assert.equal(check(".x { width: var(--a, 1px); }").length, 1);
  assert.equal(check(".x { color: var(--b, var(--a)); }").length, 1);
  assert.equal(check(".x { width: calc(var(--a, 1px) + var(--b, 2px)); }").length, 2);
  // Runtime and component variables, and tokens set only for a theme or a condition, keep their fallbacks.
  assert.deepEqual(check(".x { width: var(--vx-local, var(--a)); height: var(--c, 3px); top: var(--d, 4px); }"), []);
  // Without the token set (a single stylesheet in isolation) the rule does not run.
  assert.deepEqual(ruleErrors(inspect(".x { width: var(--a, 1px); }"), "R21"), []);
  assert.deepEqual(definedTokenFallbacks('canvas.style.cssText = "z-index:var(--a, 1000)";\nconst b = "var(--e, 1px)";', defined), [{ name: "--a", line: 1 }]);
});

test("R23 every token is read by at least two files, composition and mirrors included (R12)", () => {
  const tokensCss = [
    ":root {",
    "  --shared: 1px;",
    "  --chained: var(--shared);",
    "  --orphan: 2px;",
    "  --single: 3px;",
    "  --scripted: 8px;",
    "  --commented: 4px;",
    "  --written: 5px;",
    "  --fed: 6px;",
    "  --built-0: 1;",
    "  --transitioned: red;",
    "  --icon-sm: 14px;",
    "  transition: --transitioned var(--shared) linear;",
    "}",
  ].join("\n");
  const sources = [
    { name: "src/a.css", text: "/* var(--commented) */ .a { width: var(--chained); height: var(--single); color: var(--transitioned); --written: 1px; }" },
    { name: "src/b.css", text: ".b { width: var(--chained); }" },
    // A comment and removeProperty name a token without using it; a script that
    // feeds a token, or a stylesheet that sets it for a scope, uses it.
    { name: "src/a.ts", text: 'root.style.getPropertyValue("--scripted"); read(`--built-${index}`); size(ICON.sm); // --commented\nel.style.removeProperty("--written"); el.style.setProperty("--fed", "1");' },
    { name: "src/b.ts", text: 'size(ICON.sm); const width = "var(--scripted)"; read(`--built-${i}`); /* --commented */' },
    { name: "src/c.css", text: ".c { width: var(--fed); }" },
    { name: "src/d.css", text: "/* var(--written) */ .d { --single: 4px; }" },
    // The primitive gallery only shows tokens and never counts as a reader.
    { name: "src/test/gallery.css", text: ".g { width: var(--single); height: var(--orphan); }" },
  ];
  const usage = tokenConsumers(tokensCss, sources);
  assert.equal(usage.declared, 11);
  // --shared is read by tokens.css's own transition and, through --chained, by a.css and b.css.
  assert.deepEqual(usage.thin.map(({ name, files }) => [name, files]).sort(), [
    ["--commented", []],
    ["--orphan", []],
    ["--written", ["src/a.css"]],
  ]);
  assert.equal(usage.thin.find(({ name }) => name === "--orphan").line, 4);
  // A mirrored token counts its TypeScript table's readers.
  assert.ok(mirroredTokenReaders().get("--icon-sm").test("size(ICON.sm)"));
  assert.ok(!mirroredTokenReaders().get("--icon-stroke").test("ICON_STROKE_SMALL"));
});

test("the repository keeps one declaration per token, no dead fallbacks and no single-reader tokens (R12)", () => {
  const result = inspectDesign(fileURLToPath(new URL("../../", import.meta.url)));
  for (const rule of ["R20", "R21", "R23"]) assert.deepEqual(ruleErrors(result, rule), [], rule);
  assert.equal(result.files["setup/src/setup.css"], 0, "Setup must pass the same spacing checks as the launcher");
  assert.deepEqual(result.errors.filter(error => error.startsWith("setup/src/")), []);
  assert.ok(result.tokens.declared > 200);
  assert.deepEqual(result.tokens.thin, []);
});
