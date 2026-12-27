// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment node
import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import { GLYPH_PATH } from "./glyphConstellation";
import { CRYSTAL_GLSL, POINT_FRAGMENT, POINT_VERTEX, SIMULATION_FRAGMENT, SKY_FRAGMENT } from "./shaders";
import { WEATHER_MIST } from "./weather";

// The vertex shader with its light-theme branch and light-only helpers removed. Any edit to
// the dark path changes this hash; light-branch edits do not.
// C8b: the ring band now rides uRingAmp so the running/idle phase edges fade instead of
// cutting. That is the only intentional dark-path change; the rest is byte-identical.
// Updated for the intro's landing-ring glow (uRingGlow), which is 0 outside that wave,
// and for the crystal growth edge (uEdge), which equals uBand at rest.
const DARK_ONLY_POINT_SHA256 = "1131806a40e7ad9cd88af620f8904aa4f622c774354f0da0c432244528c8c785";

function darkOnly(vertex: string) {
  const start = vertex.indexOf("  if (uLight > .5) {");
  const end = vertex.indexOf("  } else {", start);
  expect(start).toBeGreaterThan(0);
  expect(end).toBeGreaterThan(start);
  return (vertex.slice(0, start) + vertex.slice(end))
    // Fog and lightning are 0 outside their weather, which leaves the factors below at 1.
    .replace(`${WEATHER_MIST}\n`, "")
    .replace("uniform float uCloud, uLightning;\n", "") // the light branch needs the clouds alone
    .replace(/  float veiled = uMist > 0\. \? [^\n]* : 1\.;\n/, "")
    .replace(/  darkAlpha \*= 1\. \+ \.8 \* uLightning \* [^\n]*;\n/, "")
    .replace(" * fog * veiled * ", " * fog * ")
    .replace("out float vAlpha, vHot, vSoft;", "out float vAlpha, vHot;")
    .replace(/\/\/ A stable per-point value[^\n]*\nfloat gridHash\(ivec2 v\) \{[\s\S]*?\n\}\n/, "")
    .replace("\n    vSoft = 0.;", "");
}

describe("light horizon ridge and light terrain isolation", () => {
  it("restricts ridge ink to light home horizon terrain at far crest heights", () => {
    expect(POINT_VERTEX).toMatch(/uniform float [^;]*uHome, uLight;/);
    const ridge = POINT_VERTEX.match(/float ridge = ([^;]+);/)?.[1];
    expect(ridge?.replace(/\s/g, "")).toBe(
      "uLight*uHome*(1.-uMask)*(1.-P.w)*smoothstep(6.,18.,h)*smoothstep(80.,130.,dist)",
    );
  });

  it("keeps the dark point-size and alpha expressions unchanged while isolating light-theme dots", () => {
    const darkSize = POINT_VERTEX.match(/float darkSize = ([^;]+);/)?.[1];
    expect(darkSize).toMatch(/\* \(1\. \+ 0\.75 \* ridge\)$/);
    expect(POINT_VERTEX).toContain("float darkAlpha = (.42 + 1.47 * f.b * (.55 + .45 * smoothstep(3., 20., h))) * (1. + .5 * uHome * smoothstep(10., 26., h)) * (1. - smoothstep(.35, .9, cr));");
    expect(POINT_VERTEX).toContain("darkAlpha = min(max(darkAlpha, flying * .55) * fog * veiled * uRunDim * uPointGain, .85);");
    expect(POINT_VERTEX).toContain("vAlpha = mix(darkAlpha, .95, P.w) * uLat;");
    expect(POINT_VERTEX).toContain("gl_PointSize = darkSize;");
    expect(POINT_FRAGMENT).toContain("vec3 lightInk = mix(uPoint, uAmbient, .35);");
    expect(POINT_FRAGMENT).toContain("o = uLight > .5 ? vec4(color, alpha) : vec4(color * alpha * (1. + vHot), alpha);");
  });

  it("keeps the dark path byte-identical apart from the light branch", () => {
    expect(createHash("sha256").update(darkOnly(POINT_VERTEX)).digest("hex")).toBe(DARK_ONLY_POINT_SHA256);
    expect(POINT_FRAGMENT).toContain(": (1. - smoothstep(.3, .5, r));");
  });

  it("draws light terrain as crisp near dots, sparse crest dots and a soft far tone", () => {
    // Crisp dots near the character; far points become soft splats unless they are a kept crest.
    expect(POINT_VERTEX).toContain("float far = smoothstep(32., 70., dist);");
    expect(POINT_VERTEX).toContain("float crestKeep = 1. - smoothstep(sX / 3.5 * .75, sX / 3.5, gridHash(id));");
    expect(POINT_VERTEX).toContain("float crisp = 1. - far * (1. - step(.5, crest) * crestKeep);");
    // Only crisp dots are snapped to whole device pixels; splats keep their sub-pixel size.
    expect(POINT_VERTEX).toContain("float snappedPx = mix(max(1., floor(targetCss * uDpr + .5)), targetCss * uDpr, 1. - crisp);");
    expect(POINT_VERTEX).toContain("if (clipPos.w > 0. && crisp > .5) {");
    // The far tone grows on the ridge so the skyline reads against the sky.
    expect(POINT_VERTEX).toContain("float hazeInk = .55 * (.4 + .6 * fog) * (1. + 1.4 * ridge) * (1. - flying);");
    expect(POINT_VERTEX).toContain("float lightAlpha = mix(hazeInk, dotInk, crisp) * shade * uRunDim * uPointGain;");
    expect(POINT_FRAGMENT).toContain("in float vAlpha, vHot, vSoft;");
    expect(POINT_FRAGMENT).toContain("mix(1. - smoothstep(.38, .5, r), exp(-r * r * 14.) * (1. - smoothstep(.42, .5, r)), vSoft)");
  });

  it("reduces CRYSTAL_GLSL front to the outward smoothstep when uThaw is 0", () => {
    expect(CRYSTAL_GLSL).toContain("uniform float uLat, uCry, uThaw, uBand, uEdge, uIsland, uMelt, uMask;");
    expect(CRYSTAL_GLSL).toContain("(1. - smoothstep(uCry - b, uCry, d)) * smoothstep(uThaw - b, uThaw, d)");
    const smoothstep = (edge0: number, edge1: number, x: number) => {
      const t = Math.max(0, Math.min(1, (x - edge0) / (edge1 - edge0)));
      return t * t * (3 - 2 * t);
    };
    const band = 1.5;
    for (const d of [0, 5, 30, 88.5, 90, 91.5, 160]) {
      const symmetricWithThawZero = (1 - smoothstep(90 - band, 90, d)) * smoothstep(0 - band, 0, d);
      const outwardOnly = 1 - smoothstep(90 - band, 90, d);
      expect(symmetricWithThawZero).toBeCloseTo(outwardOnly, 10);
    }
  });

  it("uses the growth edge for the crystal boundary while the ring keeps uBand", () => {
    expect(CRYSTAL_GLSL).toContain("float b = max(uEdge, .1);");
    expect(CRYSTAL_GLSL).not.toContain("float b = max(uBand, .1);");
  });
});

describe("DL-10 background lattice", () => {
  it("snaps round dots to an integer device-pixel cell with a one-pixel edge", () => {
    expect(SKY_FRAGMENT).toContain("uniform float uHorizon, uDots, uDotPitch, uDotR, uCanvasH, uLight;");
    expect(SKY_FRAGMENT).toContain("vec2 p = vec2(gl_FragCoord.x, uCanvasH - gl_FragCoord.y);");
    expect(SKY_FRAGMENT).toContain("vec2 centre = (floor(p / pitch) + .5) * pitch;");
    expect(SKY_FRAGMENT).toContain("float dotMask = 1. - smoothstep(uDotR - .5, uDotR + .5, length(p - centre));");
    expect(SKY_FRAGMENT).not.toContain("uDotPx");
    expect(SKY_FRAGMENT).not.toContain("fract(");
  });

  it("removes dots behind the Aurora page header without removing mist", () => {
    expect(SKY_FRAGMENT).toContain("uniform vec4 uQuietBand;");
    expect(SKY_FRAGMENT).toMatch(/quiet\s*=\s*mix\(1\.,\s*\.35,\s*qx\s*\*\s*qy\)/);
    // The fade runs outward from the measured rectangle, so the inside edge is
    // already fully quiet (no 50%-at-the-border dot).
    expect(SKY_FRAGMENT).toContain("smoothstep(uQuietBand.x - feather, uQuietBand.x, p.x)");
    expect(SKY_FRAGMENT).toContain("(1. - smoothstep(uQuietBand.z, uQuietBand.z + feather, p.x))");
    expect(SKY_FRAGMENT).toContain("dotVisibility = 1. - qx * qy;");
    expect(SKY_FRAGMENT).toContain("dotMask * .2 * uDots * dotVisibility");
    expect(SKY_FRAGMENT).toContain("uMist * quiet");
  });
});

describe("FX-12 glyph constellation shaders", () => {
  const body = (source: string, signature: string) => {
    const text = source.replace(/\r/g, "");
    const start = text.indexOf(signature);
    expect(start).toBeGreaterThanOrEqual(0);
    return text.slice(start, text.indexOf("\n}\n", start) + 2);
  };
  const f = (value: number) => (Number.isInteger(value) ? value.toFixed(1) : String(value));

  it("drives each glyph particle by the wall-clock envelope only, mirroring glyphPathPosition()", () => {
    const path = body(SIMULATION_FRAGMENT, "vec3 glyphPath(");
    expect(path).not.toMatch(/uDt|uTime|V\.xyz/);
    expect(path).toBe([
      "vec3 glyphPath(vec3 home, vec3 target, float seed, float seed2, float g, float f) {",
      `  float s = clamp((g - seed * ${f(GLYPH_PATH.departSpread)}) / ${f(GLYPH_PATH.travel)}, 0., 1.);`,
      "  float u = 1. - s;",
      "  float e = 1. - u * u * u * (4. - 3. * u);",
      "  vec3 p = mix(home, target, e);",
      `  p.y += (${f(GLYPH_PATH.lift)} + ${f(GLYPH_PATH.liftSpread)} * seed2) * 4. * e * (1. - e);`,
      "  if (f > 0.) {",
      `    float sink = ${f(GLYPH_PATH.sink)} * smoothstep(0., ${f(GLYPH_PATH.sinkSpan)}, f);`,
      `    float start = ${f(GLYPH_PATH.returnStart)} + ${f(GLYPH_PATH.returnSpread)} * seed;`,
      `    p = mix(target - vec3(0., sink, 0.), home, smoothstep(start, start + ${f(GLYPH_PATH.returnSpan)}, f));`,
      "  }",
      "  return p;",
      "}",
    ].join("\n"));
    // The path replaces the integrated position outright once it owns the particle.
    expect(SIMULATION_FRAGMENT).toContain(`float control = smoothstep(0., ${f(GLYPH_PATH.controlRamp)}, uGlyphPull);`);
    expect(SIMULATION_FRAGMENT).toContain("vec3 held = mix(P.xyz, glyphPath(terrain, gTarget.xyz, seed, seed2, uGlyphPull, uGlyphDrop), control);");
    // Idle particles keep the base integration and outputs.
    expect(SIMULATION_FRAGMENT).toContain("vec3 velocity = (V.xyz + acc * uDt) * exp(-6.5 * uDt);");
    expect(SIMULATION_FRAGMENT).toContain("float dd = length(dp), fp = exp(-dd * dd / 30.) * uPtrOn;");
  });

  it("leaves the idle light points exactly as before and draws both glyph tones at one size", () => {
    // With no glyph (glyphMix 0) the light alpha keeps its .85 ceiling.
    expect(POINT_VERTEX).toContain("vAlpha = mix(clamp(lightAlpha, 0., .85), clamp(glyphAlpha, 0., .92), glyphMix) * uLat;");
    expect(POINT_VERTEX).toContain("vSoft = (1. - crisp) * (1. - glyphMix);");
    expect(POINT_VERTEX).toContain("gl_PointSize = mix(snappedPx, glyphPx, glyphMix);");
    // The dot size depends on the fade only; it saturates below the second tone's weight (about .5).
    expect(POINT_VERTEX).toContain("float glyphPx = max(1., floor(mix(1.6, 3.8, smoothstep(.04, .4, P.w)) * uDpr + .5));");
  });
});
