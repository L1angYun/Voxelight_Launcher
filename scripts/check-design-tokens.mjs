import { parse } from "postcss";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { resolve, relative, join } from "node:path";
import { fileURLToPath } from "node:url";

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
// R1: the full panel curve scale. --radius-window-control is a documented
// concentric exception (md - space-1) and is checked separately.
const panelCurves = new Map([
  ["--radius-sm", "6px"], ["--radius-md", "12px"], ["--radius-lg", "16px"],
  ["--radius-xl", "20px"], ["--radius-pill", "999px"],
]);
// R8: the window chrome keeps its documented R2-05 geometry. WP-11 moved the
// window control height to the shared sm control step.
const windowControlGeometry = new Map([["min-height", "var(--control-sm)"], ["border-radius", "var(--radius-window-control)"]]);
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
  "--section-duration", "--vx-drill-content-duration", "--background-drift-duration",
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
  // The voxel glyph palette is a component identity palette, not a page
  // surface. It derives every face from --vx-glyph-base and is asserted by
  // instanceGlyphs.test.tsx; keep it carved out of R9 as the spec's "glyph
  // palette" exception.
  if (filename === "src/features/library/library-grid.css"
    && declaration.prop.startsWith("--vx-glyph-")
    && selectors.some(selector => selector.includes(".vx-instance-glyph"))) return [];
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
  // Instance identity and voxel glyph palettes derive alpha borders and face
  // shades from the per-instance --identity-color / --vx-glyph-base values.
  if (filename === "src/features/library/library-grid.css"
    && /\.(?:vx-instance-glyph|vx-instance-identity(?:__plane)?)/.test(selector)) return true;
  return false;
}
function shadowLayerAllowed(layer) {
  const value = layer.trim();
  if (!value || value === "none") return true;
  if (/^var\(--(?:shadow|edge)-[\w-]+\)$/.test(value)) return true;
  if (/^var\(--(?:glass-edge|glass-rim-highlight|vx-lens-shadow|field-focus|accent-edge)\)$/.test(value)) return true;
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

export function inspectStylesheet(css, filename) {
  const errors = []; let spacingPixels = 0;
  let sheet;
  try { sheet = parse(css, { from: filename }); }
  catch (error) { return { errors: [`${filename}: invalid CSS: ${error.reason}`], spacingPixels }; }
  sheet.walkDecls(declaration => {
    const label = `${filename}:${declaration.source?.start?.line ?? "?"}`;
    const selectors = ruleSelectors(declaration);
    const names = [declaration.prop, ...variableReferences(declaration.value)];
    for (const name of new Set(names.filter(name => pixelEncodedToken(name)
      || name === declaration.prop && repeatsPixelValue(name, declaration.value))))
      errors.push(`${label}: pixel-encoded custom property is not a design scale (${name})`);
    if (spacingScale.has(declaration.prop) && declaration.value !== spacingScale.get(declaration.prop))
      errors.push(`${label}: ${declaration.prop} must retain its scale value ${spacingScale.get(declaration.prop)}`);
    if (panelCurves.has(declaration.prop) && declaration.value !== panelCurves.get(declaration.prop))
      errors.push(`${label}: ${declaration.prop} must resolve to ${panelCurves.get(declaration.prop)}`);
    if (declaration.prop === "--radius-window-control" && declaration.value !== "8px")
      errors.push(`${label}: --radius-window-control must retain the R2-05 window-control radius 8px`);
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
        if (leading !== "normal" && !/^var\(--leading-[\w-]+\)$/.test(leading))
          errors.push(`${label}: font shorthand must use a leading token (${declaration.value})`);
      }
    }
    // R4: line heights use --leading-*; inherit is the only exception.
    if (declaration.prop === "line-height" && !/^var\(--leading-[\w-]+\)$/.test(declaration.value) && declaration.value !== "inherit")
      errors.push(`${label}: line-height must use a leading token (${declaration.value})`);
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
    // the instance identity/glyph palette.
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
  return { errors, spacingPixels };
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
  const files = [], errors = [], counts = {};
  const walk = directory => { for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const target = join(directory, entry.name);
    if (entry.isDirectory()) walk(target); else if (entry.name.endsWith(".css")) files.push(target);
  } };
  walk(join(root, "src"));
  for (const file of files.sort()) {
    const name = relative(root, file).replaceAll("\\", "/");
    const inspected = inspectStylesheet(readFileSync(file, "utf8"), name);
    errors.push(...inspected.errors); counts[name] = inspected.spacingPixels;
  }
  const library = {};
  for (const name of ["library-grid.css", "instance-detail.css"]) {
    const filename = `src/features/library/${name}`;
    try { library[filename] = readFileSync(join(root, filename), "utf8"); }
    catch { errors.push(`Missing split library stylesheet: ${filename}`); }
  }
  const libraryLines = Object.values(library).reduce((sum, css) => sum + css.trimEnd().split(/\r?\n/).length, 0);
  if (libraryLines > 900) errors.push(`Split library styles exceed 900 lines: ${libraryLines}`);
  errors.push(...repeatedSelectorLists(library));
  return { errors, files: counts, spacingPixels: Object.values(counts).reduce((sum, count) => sum + count, 0) };
}
if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL("../", import.meta.url));
  const result = inspectDesign(root), baselinePath = join(root, "scripts/design-token-baseline.json");
  if (process.argv.includes("--write-baseline")) {
    if (result.errors.length) throw new Error("Fix token violations before recording the spacing baseline\n" + result.errors.join("\n"));
    writeFileSync(baselinePath, JSON.stringify({ spacingPixels: result.spacingPixels, files: result.files }, null, 2) + "\n");
  } else {
    const baseline = JSON.parse(readFileSync(baselinePath, "utf8"));
    result.errors.push(...compareSpacingBudget(result.spacingPixels, baseline.spacingPixels));
  }
  if (result.errors.length) { console.error(result.errors.join("\n")); process.exitCode = 1; }
  else console.log(`Design tokens passed: ${Object.keys(result.files).length} stylesheets, ${result.spacingPixels} spacing pixel literals.`);
}
