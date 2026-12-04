// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment node
import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import { CRYSTAL_GLSL, POINT_FRAGMENT, POINT_VERTEX } from "./shaders";

// The vertex shader with its light-theme branch and light-only helpers removed. Any edit to
// the dark path changes this hash; light-branch edits do not.
const DARK_ONLY_POINT_SHA256 = "0df2d40cf648196ce4cc37aeca9d34f486b84375f7a07eb0a712eef9d7850322";

function darkOnly(vertex: string) {
  const start = vertex.indexOf("  if (uLight > .5) {");
  const end = vertex.indexOf("  } else {", start);
  expect(start).toBeGreaterThan(0);
  expect(end).toBeGreaterThan(start);
  return (vertex.slice(0, start) + vertex.slice(end))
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
    expect(POINT_VERTEX).toContain("darkAlpha = min(max(darkAlpha, flying * .55) * fog * uRunDim * uPointGain, .85);");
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
    expect(CRYSTAL_GLSL).toContain("uniform float uLat, uCry, uThaw, uBand, uIsland, uMelt, uMask;");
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
});
