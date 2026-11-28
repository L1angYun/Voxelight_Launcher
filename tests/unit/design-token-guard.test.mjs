import test from "node:test";
import assert from "node:assert/strict";
import { inspectStylesheet, compareSpacingBudget, repeatedSelectorLists } from "../../scripts/check-design-tokens.mjs";

const inspect = (css, filename = "src/features/demo.css") => inspectStylesheet(css, filename);
const has = (result, fragment) => result.errors.some(error => error.includes(fragment));

test("R1 panel curves keep the full six–twelve–sixteen–twenty–pill scale", () => {
  assert.deepEqual(inspect(":root { --radius-sm: 6px; --radius-md: 12px; --radius-lg: 16px; --radius-xl: 20px; --radius-pill: 999px; }", "src/design/tokens.css").errors, []);
  for (const declaration of ["--radius-lg: 12px", "--radius-xl: 24px", "--radius-sm: 4px"])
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
  assert(has(inspect(".a { font: var(--weight-regular) var(--text-body)/1.6 var(--font-ui); }"), "font shorthand must use a leading token"));
  assert.deepEqual(inspect(".a { font: var(--weight-regular) var(--text-body)/var(--leading-body) var(--font-ui); }").errors, []);
});

test("R4—R6 line height, tracking and weight are tokenised", () => {
  assert.deepEqual(inspect(".a { line-height: var(--leading-body); letter-spacing: var(--tracking-caps); font-weight: var(--weight-strong); } .b { line-height: inherit; letter-spacing: 0; }").errors, []);
  assert(has(inspect(".a { line-height: 1.6; }"), "line-height"));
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
  const window = "@layer features { .vx-window-chrome__controls .vx-button { min-height: var(--control-sm); border-radius: var(--radius-window-control); } }";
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
