import { parse } from "postcss";
import ts from "typescript";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { resolve, relative, join } from "node:path";
import { fileURLToPath } from "node:url";
import { SPRING_TOKEN_SOURCES, TIMING_TOKEN_SOURCES, WORLD_EASE_TOKEN } from "./generate-spring-easing.mjs";

// These surfaces inherit a changing host curve. A new independent radius must
// use a token; adding another inheritance exception requires explicit review.
const inheritedCurves = new Map([
  ["src/components/ui/AnchoredListbox.css", [".vx-select__button"]],
  ["src/components/ui/selection.css", [".vx-selection__mark"]],
  ["src/features/home/home.css", [".vx-launch-console__content"]],
  ["src/visual/lattice/lattice.css", [".vx-lattice-frame"]],
]);
const spacingScale = new Map(Object.entries({
  "--space-half": "2px",
  "--space-1": "4px", "--space-2": "8px", "--space-3": "12px", "--space-4": "16px",
  "--space-5": "24px", "--space-6": "32px", "--space-7": "48px", "--space-8": "64px",
}));
const spacingValues = new Set([0, 2, 4, 8, 12, 16, 24, 32, 48, 64]);
// R1: the full panel curve scale.
const panelCurves = new Map([
  ["--radius-sm", "6px"], ["--radius-md", "12px"], ["--radius-lg", "16px"],
  ["--radius-pill", "999px"],
]);
// R8: the window chrome keeps its documented R2-05 geometry. WP-11 moved the
// window control height to the shared sm control step.
const windowControlGeometry = new Map([["min-height", "var(--control-sm)"], ["border-radius", "var(--radius-pill)"]]);
// R15: stage-1 aliases and directly retired one-off names. The block is gone,
// so any remaining reference is a migration leak.
const legacyTokens = new Set([
  "--bg-base", "--bg-raised", "--bg-overlay", "--surface-solid", "--selection-fill",
  "--surface-hover", "--hairline", "--text-xs", "--text-sm", "--text-md", "--text-lg",
  "--text-xl", "--text-2xl", "--shadow-raised", "--shadow-glass", "--duration-menu-enter",
  "--duration-menu-exit", "--type-label-color", "--surface-glass", "--text-hero",
  "--ease-in-out", "--radius-glass-nav", "--vx-lens-radius-menu", "--vx-lens-menu-blur",
  "--download-rule", "--text-brand", "--text-transfer-volume", "--text-instance-title",
  "--text-instance-title-compact", "--text-identity-letter", "--text-identity-letter-compact",
  "--text-matrix-count",
]);
const controlTargets = /\.vx-button(?:--[\w-]+)?(?![\w-])|\.vx-select__button(?![\w-])|\.vx-select__option(?![\w-])|\.vx-floating-nav__item(?![\w-])|\.vx-search(?![\w-])/;
const selectedState = /\[aria-(?:selected|checked|pressed|current)|\[data-selected|\.is-selected/;
const cssNamedColors = new Set((
  "aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet brown " +
  "burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan " +
  "darkgoldenrod darkgray darkgreen darkgrey darkkhaki darkmagenta darkolivegreen darkorange darkorchid " +
  "darkred darksalmon darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet " +
  "deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro " +
  "ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki " +
  "lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow " +
  "lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray " +
  "lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine " +
  "mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen mediumturquoise " +
  "mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite navy oldlace olive olivedrab " +
  "orange orangered orchid palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru " +
  "pink plum powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown " +
  "seagreen seashell sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue tan " +
  "teal thistle tomato turquoise violet wheat white whitesmoke yellow yellowgreen"
).split(" "));
const runtimeMotionVariables = new Set([
  "--section-duration", "--vx-drill-content-duration",
]);
const motionEasingFunctions = /^(?:linear|ease|ease-in|ease-out|ease-in-out|step-start|step-end|steps\([^)]*\)|cubic-bezier\([^)]*\))$/i;

function approvedWindowGeometry(declaration, filename, selectors) {
  return filename === "src/app/shell.css" && selectors.length === 1
    && selectors[0].trim() === ".vx-window-chrome__controls .vx-button"
    && windowControlGeometry.get(declaration.prop) === declaration.value;
}
function pixelEncodedToken(name) {
  return /\d+(?:\.\d+)?px(?:-|$)/i.test(name)
    || /^--(?:text|radius)-\d+(?:$|-)/.test(name)
    || /^--space-\d+$/.test(name) && !spacingScale.has(name);
}
function repeatsPixelValue(name, value) {
  if (!name.startsWith("--") || spacingScale.has(name)) return false;
  const suffix = /(\d+)$/.exec(name);
  const pixels = /^\+?(\d+(?:\.\d*)?|\.\d+)px$/i.exec(value.trim());
  return Boolean(suffix && pixels && Number(suffix[1]) === Number(pixels[1]));
}
function variableReferences(value) {
  const names = []; let quote = "";
  for (let at = 0; at < value.length; at++) {
    const character = value[at];
    if (character === "\\") { at++; continue; }
    if (quote) { if (character === quote) quote = ""; continue; }
    if (character === '"' || character === "'") { quote = character; continue; }
    if (value.slice(at, at + 2) === "/*") {
      const end = value.indexOf("*/", at + 2); at = end < 0 ? value.length : end + 1; continue;
    }
    const variable = /^var\(\s*(--[\w-]+)/i.exec(value.slice(at));
    if (variable) { names.push(variable[1]); at += variable[0].length - 1; }
  }
  return names;
}

// Split values only at their outer level so function arguments and :is()
// groups do not break comma/whitespace based checks.
function selectorParts(value, separator) {
  const result = []; let depth = 0, quote = "", start = 0;
  for (let at = 0; at < value.length; at++) {
    const character = value[at];
    if (character === "\\") { at++; continue; }
    if (quote) { if (character === quote) quote = ""; continue; }
    if (character === '"' || character === "'") { quote = character; continue; }
    if (character === "(" || character === "[") depth++;
    else if (character === ")" || character === "]") depth--;
    else if (!depth && separator.test(character)) {
      if (value.slice(start, at).trim()) result.push(value.slice(start, at).trim());
      start = at + 1;
    }
  }
  if (value.slice(start).trim()) result.push(value.slice(start).trim());
  return result;
}
function splitTopLevel(value, separator) {
  return selectorParts(value, separator);
}
function targetsComponent(selector, family) {
  const subject = selectorParts(selector, /[\s>+~]/).at(-1) ?? "";
  if (subject.includes("::")) return false;
  let plain = "", alternate = false, cursor = 0;
  const functions = /:([\w-]+)\(/g;
  for (let match; (match = functions.exec(subject));) {
    plain += subject.slice(cursor, match.index);
    let depth = 1, end = functions.lastIndex;
    for (; end < subject.length && depth; end++) {
      if (subject[end] === "\\") { end++; continue; }
      if (subject[end] === "(") depth++;
      else if (subject[end] === ")") depth--;
    }
    if (match[1] === "is" || match[1] === "where")
      alternate ||= selectorParts(subject.slice(functions.lastIndex, end - 1), /,/).some(part => targetsComponent(part, family));
    cursor = end; functions.lastIndex = end;
  }
  plain += subject.slice(cursor);
  return family.test(plain) || alternate;
}
function subjectSelector(selector) {
  return selectorParts(selector, /[\s>+~]/).at(-1) ?? "";
}
function featureDeclaration(declaration, filename) {
  if (filename.startsWith("src/features/")) return true;
  for (let owner = declaration.parent; owner; owner = owner.parent)
    if (owner.type === "atrule" && owner.name === "layer" && /(?:^|\.)features$/.test(owner.params)) return true;
  return false;
}
function insideAtRule(declaration, name) {
  for (let owner = declaration.parent; owner; owner = owner.parent)
    if (owner.type === "atrule" && owner.name === name) return true;
  return false;
}
function forcedColors(declaration) {
  for (let owner = declaration.parent; owner; owner = owner.parent)
    if (owner.type === "atrule" && owner.name === "media" && /forced-colors/.test(owner.params)) return true;
  return false;
}
function ruleSelectors(declaration) {
  return declaration.parent.type === "rule" ? declaration.parent.selectors.map(selector => selector.trim()) : [];
}
function tokenRadius(value) {
  const normalized = value.trim();
  if (/^calc\(\s*var\(\s*--radius-(?:sm|md|lg|xl)\s*\)\s*-\s*var\(\s*--space-(?:half|[1-8])\s*\)\s*\)$/.test(normalized)) return true;
  let rest = "";
  for (let at = 0; at < normalized.length;) {
    if (normalized.slice(at, at + 4) === "var(") {
      let depth = 1; at += 4;
      while (at < normalized.length && depth) { if (normalized[at] === "(") depth++; if (normalized[at] === ")") depth--; at++; }
      if (depth) return false;
      rest += " ";
    } else rest += normalized[at++];
  }
  return rest.trim().split(/[\s/]+/).filter(Boolean).every(part => part === "0" || part === "50%");
}
function spacingLiteralCount(value) {
  return (value.match(/-?(?:\d*\.)?\d+px\b/gi) ?? []).length;
}
function spacingException(declaration, filename, selectors) {
  // The visually-hidden helper needs its conventional -1px margin; this is the
  // single documented spacing literal exception in the design system.
  return filename === "src/design/global.css" && declaration.prop === "margin"
    && declaration.value.trim() === "-1px" && selectors.includes(".sr-only");
}
function controlSelectorMatches(selectors) {
  return selectors.some(selector => {
    const subject = subjectSelector(selector);
    if (controlTargets.test(subject)) return true;
    if (/\.vx-selection\s*>\s*button(?![\w-])/.test(selector)) return true;
    if (/\.vx-rail-nav\s*>\s*button(?![\w-])/.test(selector)) return true;
    return /(?:^|[\s,(])(?:input|select|textarea)(?![\w-])/i.test(subject);
  });
}
function controlHeightAllowed(declaration, selectors) {
  const value = declaration.value.trim();
  if (value === "0" || value === "auto") return true;
  if (value === "100%" && selectors.some(selector => selector.includes(".vx-search"))) return true;
  if (/^var\(--check-size\)$/.test(value)) return selectors.some(selector => /(?:input|checkbox|radio)/i.test(selector));
  if (/^var\(--(?:control|row)-[\w-]+\)$/.test(value)) return true;
  if (!/^calc\(/.test(value)) return false;
  const remaining = value.replace(/var\(\s*--[\w-]+\s*\)/g, "0");
  return !/\d*\.?\d+(?:px|rem|em|%|dvh|vh|svh)/i.test(remaining);
}
function colorLiteral(value, declaration, filename, selectors) {
  let text = value.replace(/url\([^)]*\)/gi, " ");
  text = text.replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'/g, " ");
  text = text.replace(/\/\*[\s\S]*?\*\//g, " ");
  const hex = [...text.matchAll(/#([0-9a-f]{3,8})\b/gi)].map(match => match[0]);
  const functional = [...text.matchAll(/\b(?:rgb|rgba|hsl|hsla|oklch|oklab|lab|lch)\([^)]*\)/gi)].map(match => match[0]);
  const named = [...text.matchAll(/\b([a-z]+)\b/gi)].map(match => match[1].toLowerCase())
    .filter(word => cssNamedColors.has(word));
  if (!hex.length && !functional.length && !named.length) return [];
  if (/mask(?:-image)?$/.test(declaration.prop) && hex.every(color => color.toLowerCase() === "#000")) return [];
  // Preserve the component identity palette exception at its shared owner.
  if (filename === "src/components/instance-icon.css"
    && declaration.prop.startsWith("--vx-glyph-")
    && selectors.some(selector => selector.includes(".vx-instance-icon-tile"))) return [];
  return [...hex, ...functional, ...named];
}
function colorMixException(declaration, filename, selectors) {
  const selector = selectors.join(", ");
  if (filename === "src/features/home/home.css" && /\.vx-home::before/.test(selector)
    && /var\(--world-ink\)/.test(declaration.value)) return true;
  if (filename === "src/app/home-background.css" && /var\(--world-ink\)/.test(declaration.value)) return true;
  // The ambient layer is a light field computed from the runtime ambient
  // palette; it is a visual-system surface, not a page-specific mix.
  if (filename === "src/visual/ambient/ambient.css") return true;
  return false;
}
function shadowLayerAllowed(layer) {
  const value = layer.trim();
  if (!value || value === "none") return true;
  if (/^var\(--(?:shadow|edge)-[\w-]+\)$/.test(value)) return true;
  if (/^var\(--(?:glass-edge|glass-rim-highlight|vx-lens-shadow|field-focus|accent-edge)\)$/.test(value)) return true;
  // The focus halo (DL-01): a focused control composes its own shadow with the
  // halo the shared :focus-visible rule hands it, and a no-op when unfocused.
  if (/^var\(--(?:focus-halo(?:-[\w-]+)?|button-shadow)\)$/.test(value)) return true;
  if (/^var\(--focus-halo-active,\s*var\(--shadow-none\)\)$/.test(value)) return true;
  if (/^inset\s+(?:(?:-?\d*\.?\d+px|0)\s+){2,4}var\(--(?:border|glass-control-boundary|accent|warning|danger|success|info|text)(?:-[\w-]+)?\)$/.test(value)) return true;
  if (/^0\s+(?:0\s+){1,2}(?:\d*\.?\d+px\s+)?var\(--(?:surface|accent|border)(?:-[\w-]+)?\)$/.test(value)) return true;
  return false;
}
function durationValue(value) {
  return /^0s$/.test(value)
    || /^var\(--duration-[\w-]+\)$/.test(value)
    || [...runtimeMotionVariables].some(name => value === `var(${name})`)
    || /^var\(--delay-[\w-]+\)$/.test(value);
}
function durationOrDelay(value) {
  return durationValue(value) || /^var\(--delay-[\w-]+\)$/.test(value);
}
function easingValue(value) {
  return /^var\(--ease-[\w-]+\)$/.test(value) || motionEasingFunctions.test(value);
}
function checkMotion(declaration) {
  const value = declaration.value.trim();
  const motionProperty = ["transition", "animation", "transition-timing-function", "animation-timing-function", "transition-duration", "animation-duration"].includes(declaration.prop);
  if (value === "none" || !motionProperty) return [];
  if (/\bcubic-bezier\(/i.test(value)) return [`motion easing must use an ease token, linear or step (${declaration.value})`];
  if (declaration.prop === "transition-duration" || declaration.prop === "animation-duration") {
    return splitTopLevel(value, /,/).every(part => durationValue(part.trim())) ? [] : [`invalid motion duration (${declaration.value})`];
  }
  if (declaration.prop === "transition-timing-function" || declaration.prop === "animation-timing-function") {
    return splitTopLevel(value, /,/).every(part => /^var\(--ease-[\w-]+\)$/.test(part.trim()) || /^(?:linear|step-start|step-end|steps\([^)]*\))$/i.test(part.trim()))
      ? [] : [`motion easing must use an ease token, linear or step (${declaration.value})`];
  }
  if (declaration.prop === "transition") {
    return splitTopLevel(value, /,/).flatMap(part => {
      const tokens = part.trim().split(/\s+/).filter(Boolean);
      const invalid = tokens.find(token => /^\d*\.?\d+m?s$/i.test(token) || /^var\(--(?:menu-enter|menu-exit)\b/.test(token));
      if (invalid) return [`invalid transition duration (${part.trim()})`];
      const invalidEase = tokens.find(token => motionEasingFunctions.test(token) && !/^(?:linear|step-start|step-end|steps\([^)]*\))$/i.test(token));
      if (invalidEase) return [`transition easing must be a token, linear or step (${invalidEase})`];
      const hasDuration = tokens.some(token => durationOrDelay(token) || /^var\(--duration-[\w-]+\)$/.test(token));
      const hasEasing = tokens.some(token => easingValue(token));
      return hasDuration && hasEasing ? [] : [`transition must declare a token duration and easing (${part.trim()})`];
    });
  }
  if (declaration.prop === "animation") {
    const tokens = splitTopLevel(value, /,/).flatMap(part => part.trim().split(/\s+/)).filter(Boolean);
    const invalid = tokens.find(token => /^\d*\.?\d+m?s$/i.test(token) && !durationOrDelay(token));
    if (invalid) return [`invalid animation duration (${declaration.value})`];
    const invalidEase = tokens.find(token => motionEasingFunctions.test(token) && !/^(?:linear|step-start|step-end|steps\([^)]*\))$/i.test(token));
    return invalidEase ? [`animation easing must be a token, linear or step (${invalidEase})`] : [];
  }
  return [];
}
function checkSpacing(declaration, filename, selectors) {
  if (!/^(?:padding|margin)(?:-.+)?$|^(?:row-|column-)?gap$/.test(declaration.prop)) return [];
  if (spacingException(declaration, filename, selectors)) return [];
  const literals = declaration.value.match(/-?(?:\d*\.)?\d+px\b/gi) ?? [];
  return literals.flatMap(literal => {
    const pixels = Number.parseFloat(literal);
    return Number.isFinite(pixels) && spacingValues.has(pixels) ? [] : [`spacing literal is outside the 2-4-8-12-16-24-32-48-64 scale (${literal})`];
  });
}

function insideLayer(node, layer) {
  for (let owner = node.parent; owner; owner = owner.parent)
    if (owner.type === "atrule" && owner.name === "layer" && owner.params.split(",").some(name => name.trim() === layer)) return true;
  return false;
}
// R17 (DL-01): the base layer holds element resets only. A .vx- component rule
// there loses to every primitive and feature rule whatever its specificity,
// which is how the dialog title fell to 16px inside a page shell.
function baseLayerComponentSelectors(rule) {
  if (!insideLayer(rule, "base")) return [];
  return (rule.selectors ?? []).filter(selector => /\.vx-[\w-]/.test(selector));
}
// R18 (DL-01, report mode): motion tiers have one source, data-motion-tier on
// <html> and the tokens it zeroes. A rule outside tokens.css that keys a tier
// input attribute and only changes transition, animation or will-change
// duplicates that source. Existing blocks are recorded in the baseline and
// migrate in DL-08; a new one fails. Scroll-driven animations keep their
// explicit `animation: none`, because a zero duration cannot stop a timeline.
// The degraded states that feed resolveMotionTier(); a positive state such as
// [data-effects="full"] or :not([data-motion-tier="none"]) is a full-tier rule.
const DEGRADED_STATE = /\[data-(?:(?:reduced-motion|high-contrast|reduced-transparency)=["']?true["']?|effects=["']?lite["']?|motion-tier=["']?(?:none|fade)["']?)\]/;
const DEGRADED_STATE_ALL = new RegExp(DEGRADED_STATE.source, "g");
const MOTION_ONLY_PROPERTY = /^(?:transition(?:-[\w-]+)?|animation(?:-[\w-]+)?|will-change)$/;
function withoutNegations(selector) {
  let result = "";
  for (let at = 0; at < selector.length; at++) {
    if (selector.startsWith(":not(", at)) {
      let depth = 1;
      for (at += 5; at < selector.length && depth; at++) {
        if (selector[at] === "(") depth++;
        else if (selector[at] === ")") depth--;
      }
      at--;
      continue;
    }
    result += selector[at];
  }
  return result;
}
function keysDegradedState(selector) {
  return DEGRADED_STATE.test(withoutNegations(selector));
}
function withoutTierAttributes(selector) {
  return selector.replace(DEGRADED_STATE_ALL, "").replace(/(^|[\s>+~(,]):root(?=[\s>+~)]|$)/g, "$1").replace(/\s+/g, " ").trim();
}
// Classes on the subject compound of a selector, for example .vx-task-row in
// `.vx-task-list > .vx-task-row-slot:nth-child(-n + 60) > .vx-task-row`.
function subjectClasses(selector) {
  return withoutNegations(subjectSelector(withoutTierAttributes(selector))).match(/\.[\w-]+/g) ?? [];
}
function scrollDrivenSubjects(sheet) {
  const subjects = new Set();
  sheet.walkDecls(/^animation-timeline$/, declaration => {
    if (declaration.parent.type !== "rule") return;
    for (const selector of declaration.parent.selectors) for (const name of subjectClasses(selector)) subjects.add(name);
  });
  return subjects;
}
export function motionTierOverrides(sheet, filename) {
  if (filename === "src/design/tokens.css") return [];
  const scrollDriven = scrollDrivenSubjects(sheet), found = [];
  sheet.walkRules(rule => {
    const selectors = rule.selectors ?? [];
    if (!selectors.some(keysDegradedState)) return;
    const declarations = (rule.nodes ?? []).filter(node => node.type === "decl");
    if (!declarations.length || !declarations.every(declaration => MOTION_ONLY_PROPERTY.test(declaration.prop))) return;
    const stopsTimeline = declarations.every(declaration => declaration.prop === "animation" && declaration.value.trim() === "none")
      && selectors.every(selector => subjectClasses(selector).some(name => scrollDriven.has(name)));
    if (stopsTimeline) return;
    found.push(`${filename}:${rule.source?.start?.line ?? "?"}: ${selectors.join(", ")}`);
  });
  return found;
}
// Report-mode guards record today's offenders per stylesheet; a stylesheet
// that gains one fails, one that loses some passes until the baseline is
// rewritten.
function compareReportBaseline(actual, baseline, describe) {
  const errors = [];
  for (const [file, entries] of Object.entries(actual)) {
    const allowed = baseline[file] ?? 0;
    if (entries.length > allowed) errors.push(`${file}: ${describe(entries.length, allowed)}\n  ${entries.join("\n  ")}`);
  }
  return errors;
}
export function compareMotionTierBaseline(actual, baseline = {}) {
  return compareReportBaseline(actual, baseline, (count, allowed) =>
    `${count} motion-tier override blocks exceed the baseline ${allowed}; key the motion off data-motion-tier tokens instead (R18)`);
}
// R19 (DL-01, report mode): line heights are integer pixels (--lh-*), and a
// pixel line height inherits as pixels rather than as a ratio of the new size:
// a caption under 22px body leading reads loose, a heading under it overlaps.
// A rule that sets font-size therefore sets the line height with it, as
// line-height in the same rule or a font shorthand that carries one (a --type-*
// composite or size/leading). Existing long-hand rules are recorded in the
// baseline and migrate in DL-08; a new one fails.
function fontShorthandSetsLeading(value) {
  return /^var\(--type-[\w-]+\)$/.test(value) || splitTopLevel(value, /\//).length > 1;
}
export function unpairedFontSizes(sheet, filename) {
  const found = [];
  sheet.walkRules(rule => {
    if (rule.parent?.type === "atrule" && /keyframes$/i.test(rule.parent.name)) return;
    const declarations = (rule.nodes ?? []).filter(node => node.type === "decl");
    if (!declarations.some(declaration => declaration.prop === "font-size")) return;
    if (declarations.some(declaration => declaration.prop === "line-height"
      || declaration.prop === "font" && fontShorthandSetsLeading(declaration.value.trim()))) return;
    found.push(`${filename}:${rule.source?.start?.line ?? "?"}: ${(rule.selectors ?? [rule.selector]).join(", ")}`);
  });
  return found;
}
export function compareFontSizeBaseline(actual, baseline = {}) {
  return compareReportBaseline(actual, baseline, (count, allowed) =>
    `${count} font-size rules without a line height exceed the baseline ${allowed}; use a --type-* composite or pair line-height: var(--lh-*) in the same rule (R19)`);
}

function conditionChain(node) {
  const chain = [];
  for (let owner = node.parent; owner && owner.type !== "root"; owner = owner.parent)
    chain.unshift(owner.type === "rule" ? owner.selector.replace(/\s+/g, " ") : `@${owner.name} ${owner.params}`);
  return chain;
}
// R20 (DL-01): one declaration per property. A property repeated inside one
// rule is always dead, and a custom property declared twice for the same
// selector under the same conditions in one stylesheet leaves a dead value
// behind (tokens.css once redefined the ambient defaults in a second :root
// block). Ordinary properties may still restate a value for a narrower
// selector, which is the cascade at work, not a duplicate.
export function duplicateDeclarations(sheet, filename) {
  const errors = [], seen = new Map();
  sheet.walkRules(rule => {
    if (rule.parent?.type === "atrule" && /keyframes$/i.test(rule.parent.name)) return;
    const conditions = conditionChain(rule), local = new Map();
    for (const node of rule.nodes ?? []) {
      if (node.type !== "decl") continue;
      const line = node.source?.start?.line ?? "?";
      if (local.has(node.prop)) {
        errors.push(`${filename}:${line}: ${node.prop} is declared twice in one rule (first at line ${local.get(node.prop)}) (R20)`);
        continue;
      }
      local.set(node.prop, line);
      if (!node.prop.startsWith("--")) continue;
      for (const selector of rule.selectors ?? []) {
        const key = [...conditions, selector.trim().replace(/\s+/g, " "), node.prop].join(" / ");
        const first = seen.get(key);
        if (!first) seen.set(key, { rule, line });
        else if (first.rule !== rule)
          errors.push(`${filename}:${line}: ${node.prop} is declared again for ${selector.trim()} (first at line ${first.line}); keep one declaration per token and theme (R20)`);
      }
    }
  });
  return errors;
}
// R21 (DL-01): a token tokens.css always defines takes no var() fallback. The
// fallback is dead code that drifts: the static ambient blur fell back to 68px
// while the token said 72px. "Always defined" means declared on a plain :root
// rule outside any media or supports condition.
export function alwaysDefinedTokens(tokensCss) {
  const defined = new Set();
  parse(tokensCss, { from: "src/design/tokens.css" }).walkDecls(declaration => {
    if (!declaration.prop.startsWith("--") || declaration.parent.type !== "rule") return;
    if (!declaration.parent.selectors.some(selector => selector.trim() === ":root")) return;
    for (let owner = declaration.parent.parent; owner && owner.type !== "root"; owner = owner.parent)
      if (owner.type === "atrule" && owner.name !== "layer") return;
    defined.add(declaration.prop);
  });
  return defined;
}
export function definedTokenFallbacks(text, defined) {
  const found = [];
  for (const match of text.matchAll(/var\(\s*(--[\w-]+)\s*,/g))
    if (defined.has(match[1])) found.push({ name: match[1], line: text.slice(0, match.index).split("\n").length });
  return found;
}
// R23 (R12): a token is a shared design decision, so at least two files read it
// (a stylesheet, a script, tokens.css's own base rules, or the setup app). A
// token composed into another token is read wherever that token is read. A
// token mirrored by a TypeScript table also counts that table's readers: the
// MOTION values the generator writes (read through their MOTION path) and the
// icon steps (read through ICON.<step>, ICON_STROKE and ICON_STROKE_SMALL) and the
// lattice outset (LATTICE_CONTOUR_OUTSET_PX). A
// script that builds a token name from a prefix reads every token with it. The
// primitive gallery under src/test/ only shows the tokens, so it does not count.
// A value only one place uses belongs on a shared step, not in its own token.
const MIRROR_TABLES = new Set(["src/design/motion.ts", "src/design/icons.ts", "src/visual/lattice/grammar.ts"]);
export function mirroredTokenReaders() {
  const motionPath = path => path.length === 1 ? `MOTION.${path[0]}` : path.join(".");
  const mirrors = new Map();
  for (const { token, path } of TIMING_TOKEN_SOURCES) mirrors.set(`--${token}`, motionPath(path));
  for (const { token, path } of SPRING_TOKEN_SOURCES) {
    mirrors.set(`--duration-spring-${token}`, motionPath(path));
    mirrors.set(`--ease-spring-${token}`, motionPath(path));
  }
  mirrors.set(`--${WORLD_EASE_TOKEN}`, "world.settleRate");
  for (const step of ["xs", "sm", "md", "lg", "xl"]) mirrors.set(`--icon-${step}`, `ICON.${step}`);
  mirrors.set("--icon-stroke", "ICON_STROKE");
  mirrors.set("--icon-stroke-small", "ICON_STROKE_SMALL");
  mirrors.set("--lattice-outset", "LATTICE_CONTOUR_OUTSET_PX");
  const escape = text => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new Map([...mirrors].map(([token, reader]) => [token, new RegExp(`(?<![\\w$])${escape(reader)}(?![\\w])`)]));
}
// React converts nonzero numeric spacing and radii to pixels. Check literal
// JSX style objects as well as stylesheets, leaving measured values alone.
export function inlineStyleErrors(text, filename) {
  if (!filename.endsWith(".tsx") || !/\bstyle\s*=/.test(text)) return [];
  const source = ts.createSourceFile(filename, text, ts.ScriptTarget.Latest, false);
  const errors = [];
  function unwrap(node) {
    while (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isSatisfiesExpression(node))
      node = node.expression;
    return node;
  }
  function checkField(field) {
    if (!ts.isPropertyAssignment(field) || !field.name.text) return;
    const name = field.name.text;
    const prop = name.replace(/[A-Z]/g, letter => "-" + letter.toLowerCase());
    const literal = unwrap(field.initializer);
    const value = ts.isStringLiteralLike(literal) ? literal.text : literal.getText(source);
    const numeric = /^-?\d*\.?\d+$/.test(value);
    if (!ts.isStringLiteralLike(literal) && !numeric) return;
    const pixels = numeric && Number(value) !== 0;
    const spacing = /^(?:margin|padding)(?:-|$)|^(?:row-|column-)?gap$/.test(prop);
    const radius = /^border(?:-.*)?-radius$/.test(prop);
    if ((spacing && (pixels || spacingLiteralCount(value))) || (radius && !tokenRadius(value))
      || colorLiteral(value, { prop }, filename, []).length) {
      const { line } = source.getLineAndCharacterOfPosition(field.getStart(source));
      errors.push(filename + ":" + (line + 1) + ": inline " + name + " must use a design token (" + value + ")");
    }
  }
  function visit(node) {
    if (ts.isJsxAttribute(node) && node.name.text === "style" && node.initializer
      && ts.isJsxExpression(node.initializer) && node.initializer.expression) {
      const style = unwrap(node.initializer.expression);
      if (ts.isObjectLiteralExpression(style)) style.properties.forEach(checkField);
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
  return errors;
}

/** Script text with its comments blanked, parsed rather than pattern-matched. */
export function scriptCode(text, fileName) {
  const source = ts.createSourceFile(fileName, text, ts.ScriptTarget.Latest, false);
  const comments = new Map();
  const visit = node => {
    for (const range of ts.getLeadingCommentRanges(text, node.pos) ?? []) comments.set(range.pos, range.end);
    for (const range of ts.getTrailingCommentRanges(text, node.end) ?? []) comments.set(range.pos, range.end);
    for (const child of node.getChildren(source)) visit(child);
  };
  visit(source);
  let code = "", at = 0;
  for (const [pos, end] of [...comments].sort((left, right) => left[0] - right[0])) {
    if (pos < at) continue;
    code += `${text.slice(at, pos)} `;
    at = end;
  }
  return code + text.slice(at);
}

/**
 * The part of a file that uses a token: its code, never its comments. A
 * stylesheet uses a token in a value or an at-rule prelude, or by setting it
 * for a scope (another surface tuning a shared knob). A script uses it in code,
 * writes included: the script that feeds a token (a setting, a measured value)
 * and the stylesheet that paints with it are the two ends of one contract.
 * removeProperty only clears the script's own write and is not a use.
 */
export function tokenReadingText(name, text) {
  if (name.endsWith(".css")) {
    let sheet;
    try { sheet = parse(text, { from: name }); } catch { return ""; }
    const parts = [];
    sheet.walkDecls(declaration => {
      parts.push(declaration.value);
      if (declaration.prop.startsWith("--")) parts.push(declaration.prop);
    });
    sheet.walkAtRules(rule => { parts.push(rule.params); });
    return parts.join("\n");
  }
  if (!/\.[cm]?[jt]sx?$/.test(name)) return text;
  return scriptCode(text, name).replace(/\.removeProperty\(\s*(["'`])--[\w-]+\1/g, ".removeProperty($1$1");
}

export function tokenConsumers(tokensCss, sources) {
  const sheet = parse(tokensCss, { from: "src/design/tokens.css" });
  const declared = new Map(), composedInto = new Map(), direct = new Map();
  const add = (map, key, value) => { if (!map.has(key)) map.set(key, new Set()); map.get(key).add(value); };
  sheet.walkDecls(declaration => {
    if (declaration.prop.startsWith("--") && !declared.has(declaration.prop))
      declared.set(declaration.prop, declaration.source?.start?.line ?? 0);
  });
  sheet.walkDecls(declaration => {
    // A registered property also transitions by name: `transition: --accent var(--duration-slow) ...`.
    for (const name of new Set([...declaration.value.matchAll(/--[\w-]+/g)].map(match => match[0]))) {
      if (!declared.has(name) || name === declaration.prop) continue;
      if (declared.has(declaration.prop)) add(composedInto, name, declaration.prop);
      else add(direct, name, "src/design/tokens.css");
    }
  });
  const readers = sources.filter(({ name }) => !name.startsWith("src/test/"))
    .map(({ name, text }) => ({ name, text: tokenReadingText(name, text) }));
  for (const { name, text } of readers)
    for (const match of text.matchAll(/--[\w-]+/g)) if (declared.has(match[0])) add(direct, match[0], name);
  // A script that builds the name, `--ambient-peak-${index}`, reads every token with that prefix.
  for (const { name, text } of readers)
    for (const match of text.matchAll(/--([\w-]+-)\$\{/g))
      for (const token of declared.keys()) if (token.startsWith(`--${match[1]}`)) add(direct, token, name);
  for (const [token, reader] of mirroredTokenReaders()) {
    if (!declared.has(token)) continue;
    for (const { name, text } of readers) if (!MIRROR_TABLES.has(name) && reader.test(text)) add(direct, token, name);
  }
  const resolved = new Map();
  const consumersOf = (token, path = new Set()) => {
    if (resolved.has(token)) return resolved.get(token);
    if (path.has(token)) return new Set();
    path.add(token);
    const found = new Set(direct.get(token) ?? []);
    for (const parent of composedInto.get(token) ?? []) for (const file of consumersOf(parent, path)) found.add(file);
    path.delete(token);
    resolved.set(token, found);
    return found;
  };
  const thin = [];
  for (const [name, line] of declared) {
    const files = [...consumersOf(name)].sort();
    if (files.length < 2) thin.push({ name, line, files });
  }
  return { declared: declared.size, thin };
}

export function inspectStylesheet(css, filename, { definedTokens } = {}) {
  const errors = []; let spacingPixels = 0;
  let sheet;
  try { sheet = parse(css, { from: filename }); }
  catch (error) { return { errors: [`${filename}: invalid CSS: ${error.reason}`], spacingPixels, motionOverrides: [], unpairedFontSizes: [] }; }
  sheet.walkRules(rule => {
    const offenders = baseLayerComponentSelectors(rule);
    if (offenders.length)
      errors.push(`${filename}:${rule.source?.start?.line ?? "?"}: .vx- component selectors belong in @layer primitives or features, not @layer base (${offenders.join(", ")})`);
  });
  const motionOverrides = motionTierOverrides(sheet, filename);
  const fontSizes = unpairedFontSizes(sheet, filename);
  errors.push(...duplicateDeclarations(sheet, filename));
  sheet.walkDecls(declaration => {
    const label = `${filename}:${declaration.source?.start?.line ?? "?"}`;
    const selectors = ruleSelectors(declaration);
    const names = [declaration.prop, ...variableReferences(declaration.value)];
    if (definedTokens) for (const { name } of definedTokenFallbacks(declaration.value, definedTokens))
      errors.push(`${label}: ${name} is always defined in tokens.css; drop its var() fallback (R21)`);
    for (const name of new Set(names.filter(name => pixelEncodedToken(name)
      || name === declaration.prop && repeatsPixelValue(name, declaration.value))))
      errors.push(`${label}: pixel-encoded custom property is not a design scale (${name})`);
    if (spacingScale.has(declaration.prop) && declaration.value !== spacingScale.get(declaration.prop))
      errors.push(`${label}: ${declaration.prop} must retain its scale value ${spacingScale.get(declaration.prop)}`);
    if (panelCurves.has(declaration.prop) && declaration.value !== panelCurves.get(declaration.prop))
      errors.push(`${label}: ${declaration.prop} must resolve to ${panelCurves.get(declaration.prop)}`);
    for (const name of names) if (legacyTokens.has(name))
      errors.push(`${label}: retired token is still referenced (${name})`);
    if (legacyTokens.has(declaration.prop))
      errors.push(`${label}: retired token is still defined (${declaration.prop})`);
    const tokensFile = filename === "src/design/tokens.css";
    const radiusProperty = /^border(?:-(?:top|bottom)-(?:left|right))?-radius$/.test(declaration.prop);
    if (featureDeclaration(declaration, filename) && (radiusProperty || ["height", "min-height", "block-size", "min-block-size"].includes(declaration.prop))
      && selectors.some(selector => targetsComponent(selector, /\.vx-button(?:--[\w-]+)?(?![\w-])/))
      && !approvedWindowGeometry(declaration, filename, selectors))
      errors.push(`${label}: feature styles cannot override button geometry (${declaration.prop})`);
    if (radiusProperty
      && selectors.some(selector => targetsComponent(selector, /\.vx-(?:panel|card)(?:--[\w-]+)?(?![\w-])/))
      && !/^var\(--radius-(?:sm|md|lg|xl)\)$/.test(declaration.value))
      errors.push(`${label}: panel/card radius must use the six, twelve, sixteen or twenty pixel scale (${declaration.value})`);
    if (radiusProperty) {
      const allowedInheritance = declaration.value === "inherit" && declaration.parent.type === "rule"
        && declaration.parent.selector.split(",").every(selector => inheritedCurves.get(filename)?.includes(selector.trim()));
      if (!allowedInheritance && !tokenRadius(declaration.value)) errors.push(`${label}: radius must use a token, 0 or 50% (${declaration.value})`);
    }
    // R3: font sizes may only use the five text steps. The font shorthand is
    // accepted when it delegates to a --type-* composite token.
    if (declaration.prop === "font-size" && !/^var\(--text-(?:caption|body|subhead|title|heading)\)$/.test(declaration.value))
      errors.push(`${label}: font-size must use a text token (${declaration.value})`);
    if (declaration.prop === "font" && declaration.value !== "inherit"
      && !/^var\(--type-[\w-]+\)$/.test(declaration.value)) {
      const shorthand = splitTopLevel(declaration.value, /\//);
      const size = shorthand[0]?.trim().split(/\s+/).at(-1) ?? "";
      if (!/^var\(--text-(?:caption|body|subhead|title|heading)\)$/.test(size))
        errors.push(`${label}: font shorthand must use a text token for its size (${declaration.value})`);
      if (shorthand.length > 1) {
        const leading = shorthand[1].trim().split(/\s+/)[0];
        if (leading !== "normal" && !/^var\(--lh-[\w-]+\)$/.test(leading))
          errors.push(`${label}: font shorthand must use an --lh-* line-height step (${declaration.value})`);
      }
    }
    // R4 (DL-01): line heights are the integer --lh-* pixel steps, never a ratio
    // (14px x 1.6 = 22.4px left rows a pixel apart); inherit is the only exception.
    if (declaration.prop === "line-height" && !/^var\(--lh-[\w-]+\)$/.test(declaration.value) && declaration.value !== "inherit")
      errors.push(`${label}: line-height must use an --lh-* line-height step (${declaration.value})`);
    // R5: letter spacing uses --tracking-* or zero.
    if (declaration.prop === "letter-spacing" && declaration.value !== "0" && !/^var\(--tracking-[\w-]+\)$/.test(declaration.value))
      errors.push(`${label}: letter-spacing must use a tracking token or 0 (${declaration.value})`);
    // R6: font weight uses --weight-*; @font-face descriptors are exempt.
    if (declaration.prop === "font-weight" && !insideAtRule(declaration, "font-face")
      && !/^var\(--weight-[\w-]+\)$/.test(declaration.value))
      errors.push(`${label}: font-weight must use a weight token (${declaration.value})`);
    // R7: spacing literals must be scale values and are budgeted to zero.
    errors.push(...checkSpacing(declaration, filename, selectors).map(error => `${label}: ${error}`));
    if (/^(?:padding|margin)(?:-.+)?$|^(?:row-|column-)?gap$/.test(declaration.prop)
      && !spacingException(declaration, filename, selectors)) {
      spacingPixels += spacingLiteralCount(declaration.value);
    }
    // R8: control heights use --control-* / --row-* (or --check-size for boxes).
    if (["height", "min-height", "block-size", "min-block-size"].includes(declaration.prop) && controlSelectorMatches(selectors)
      && !approvedWindowGeometry(declaration, filename, selectors) && !controlHeightAllowed(declaration, selectors))
      errors.push(`${label}: control height must use --control-* or --row-* (${declaration.value})`);
    // R9: colours stay in tokens.css. Forced colors system colours, transparent
    // and mask literals are the documented exceptions.
    if (!tokensFile && !forcedColors(declaration)) {
      const literals = colorLiteral(declaration.value, declaration, filename, selectors);
      if (literals.length) errors.push(`${label}: colour literal outside tokens.css (${literals.join(", ")})`);
    }
    // R10: feature-layer color-mix is limited to the documented vignettes and
    // the shared visual-system styles.
    if (featureDeclaration(declaration, filename) && /color-mix\(/i.test(declaration.value)
      && !colorMixException(declaration, filename, selectors))
      errors.push(`${label}: color-mix is not allowed in feature styles (${declaration.value})`);
    // R11: shadows are composed from shadow/edge tokens and token borders.
    if (declaration.prop === "box-shadow") {
      for (const layer of splitTopLevel(declaration.value, /,/)) if (!shadowLayerAllowed(layer))
        errors.push(`${label}: box-shadow must use shadow, edge or border tokens (${declaration.value})`);
    }
    // R12: z-index uses --z-* or a component-local -1..4.
    if (declaration.prop === "z-index" && !/^var\(--z-[\w-]+\)$/.test(declaration.value) && !/^-?[0-4]$/.test(declaration.value))
      errors.push(`${label}: z-index must use a z token or a local -1..4 (${declaration.value})`);
    // R13: opacity uses 0, 1, --opacity-* or an ambient runtime value.
    if (declaration.prop === "opacity"
      && !/^(?:0|1|var\(--opacity-[\w-]+\)|var\(--ambient-[\w-]+\)|calc\(.+\))$/.test(declaration.value))
      errors.push(`${label}: opacity must use 0, 1 or an opacity token (${declaration.value})`);
    // R14: motion durations and easings are tokenised, with the app's runtime
    // tier variables kept as documented exceptions.
    errors.push(...checkMotion(declaration).map(error => `${label}: ${error}`));
    // R16: selected states use the neutral selection language. --accent-ink is
    // the one allowed accent reference (listbox check mark).
    if (selectedState.test(selectors.join(" "))) {
      const accents = [...new Set(variableReferences(declaration.value))].filter(name => name.startsWith("--accent") && name !== "--accent-ink");
      if (accents.length) errors.push(`${label}: selected state cannot use ${accents.join(", ")} (R16)`);
    }
  });
  return { errors, spacingPixels, motionOverrides, unpairedFontSizes: fontSizes };
}
export function compareSpacingBudget(actual, maximum) {
  if (!Number.isSafeInteger(maximum) || maximum < 0) return ["Spacing baseline must be a nonnegative integer"];
  return actual <= maximum ? [] : [`Spacing pixel literals increased: ${actual} > ${maximum}`];
}
export function repeatedSelectorLists(sheets) {
  const seen = new Map(), errors = [];
  for (const [filename, css] of Object.entries(sheets)) parse(css, { from: filename }).walkRules(rule => {
    const conditions = [];
    for (let parent = rule.parent; parent?.type !== "root"; parent = parent.parent) {
      if (parent.type === "atrule") conditions.unshift(`@${parent.name} ${parent.params}`);
      else if (parent.type === "rule") conditions.unshift(parent.selector);
    }
    const location = `${filename}:${rule.source.start.line}`, duplicates = [];
    for (const selector of rule.selectors.map(value => value.trim())) {
      const key = [...conditions, selector].join(" / ");
      if (seen.has(key)) duplicates.push(`${selector} (first at ${seen.get(key)})`);
      else seen.set(key, location);
    }
    if (duplicates.length) errors.push(`${location}: repeated selectors: ${duplicates.join(", ")}`);
  });
  return errors;
}
export function inspectDesign(root) {
  const errors = [], counts = {}, motionOverrides = {}, unpairedFontSizes = {};
  // Stylesheets and non-test scripts under a directory.
  const collect = (directory, found = []) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const target = join(directory, entry.name);
      if (entry.isDirectory()) collect(target, found);
      else if (entry.name.endsWith(".css") || /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name)) found.push(target);
    }
    return found;
  };
  // Setup imports the launcher's tokens and follows the same stylesheet rules.
  const all = collect(join(root, "src"));
  const setup = join(root, "setup/src");
  if (existsSync(setup)) collect(setup, all);
  const files = all.filter(file => file.endsWith(".css")), scripts = all.filter(file => !file.endsWith(".css"));
  const tokensCss = readFileSync(join(root, "src/design/tokens.css"), "utf8");
  const definedTokens = alwaysDefinedTokens(tokensCss);
  const sources = [];
  for (const file of files.sort()) {
    const name = relative(root, file).replaceAll("\\", "/"), css = readFileSync(file, "utf8");
    const inspected = inspectStylesheet(css, name, { definedTokens });
    errors.push(...inspected.errors); counts[name] = inspected.spacingPixels;
    if (inspected.motionOverrides.length) motionOverrides[name] = inspected.motionOverrides;
    if (inspected.unpairedFontSizes.length) unpairedFontSizes[name] = inspected.unpairedFontSizes;
    if (name !== "src/design/tokens.css") sources.push({ name, text: css });
  }
  // R21 covers inline styles in scripts too (style objects, cssText).
  for (const file of scripts.sort()) {
    const name = relative(root, file).replaceAll("\\", "/"), text = readFileSync(file, "utf8");
    errors.push(...inlineStyleErrors(text, name));
    for (const { name: token, line } of definedTokenFallbacks(text, definedTokens))
      errors.push(`${name}:${line}: ${token} is always defined in tokens.css; drop its var() fallback (R21)`);
    sources.push({ name, text });
  }
  const tokens = tokenConsumers(tokensCss, sources);
  for (const { name, line, files } of tokens.thin)
    errors.push(`src/design/tokens.css:${line}: ${name} is read by ${files.length ? `only ${files[0]}` : "nothing"}; `
      + "put the value on a shared step or give the token a second reader (R23)");
  const library = {};
  for (const name of ["library-grid.css", "instance-detail.css"]) {
    const filename = `src/features/library/${name}`;
    try { library[filename] = readFileSync(join(root, filename), "utf8"); }
    catch { errors.push(`Missing split library stylesheet: ${filename}`); }
  }
  const libraryLines = Object.values(library).reduce((sum, css) => sum + css.trimEnd().split(/\r?\n/).length, 0);
  if (libraryLines > 900) errors.push(`Split library styles exceed 900 lines: ${libraryLines}`);
  errors.push(...repeatedSelectorLists(library));
  return { errors, files: counts, spacingPixels: Object.values(counts).reduce((sum, count) => sum + count, 0), motionOverrides, unpairedFontSizes, tokens };
}
const reportCounts = report => Object.fromEntries(Object.entries(report).map(([file, entries]) => [file, entries.length]));
const reportTotal = report => Object.values(report).reduce((sum, entries) => sum + entries.length, 0);
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL("../", import.meta.url));
  const result = inspectDesign(root), baselinePath = join(root, "scripts/design-token-baseline.json");
  if (process.argv.includes("--write-baseline")) {
    if (result.errors.length) throw new Error("Fix token violations before recording the spacing baseline\n" + result.errors.join("\n"));
    writeFileSync(baselinePath, JSON.stringify({ spacingPixels: result.spacingPixels, files: result.files,
      motionTierOverrides: reportCounts(result.motionOverrides), unpairedFontSizes: reportCounts(result.unpairedFontSizes) }, null, 2) + "\n");
  } else {
    const baseline = JSON.parse(readFileSync(baselinePath, "utf8"));
    result.errors.push(...compareSpacingBudget(result.spacingPixels, baseline.spacingPixels));
    result.errors.push(...compareMotionTierBaseline(result.motionOverrides, baseline.motionTierOverrides));
    result.errors.push(...compareFontSizeBaseline(result.unpairedFontSizes, baseline.unpairedFontSizes));
  }
  if (process.argv.includes("--report-motion"))
    for (const entries of Object.values(result.motionOverrides)) for (const entry of entries) console.log(`  motion-tier override: ${entry}`);
  if (process.argv.includes("--report-font-size"))
    for (const entries of Object.values(result.unpairedFontSizes)) for (const entry of entries) console.log(`  font-size without line height: ${entry}`);
  if (result.errors.length) { console.error(result.errors.join("\n")); process.exitCode = 1; }
  else console.log(`Design tokens passed: ${Object.keys(result.files).length} stylesheets, ${result.spacingPixels} spacing pixel literals; `
    + `tokens: ${result.tokens.declared} declared, every one read by at least two files; `
    + `motion-tier report: ${reportTotal(result.motionOverrides)} override blocks in ${Object.keys(result.motionOverrides).length} stylesheets still duplicate data-motion-tier `
    + `(baseline, migrate in DL-08; --report-motion lists them); font-size report: ${reportTotal(result.unpairedFontSizes)} rules in `
    + `${Object.keys(result.unpairedFontSizes).length} stylesheets set font-size without a line height (baseline, migrate in DL-08; --report-font-size lists them).`);
}
