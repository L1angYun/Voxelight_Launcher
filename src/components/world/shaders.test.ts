// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment node
import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import { CRYSTAL_GLSL, POINT_FRAGMENT, POINT_VERTEX } from "./shaders";

// Updated deliberately for Item 11 light-theme crafted terrain dots while
// preserving the uLight < .5 dark path verbatim.
const DARK_STRIPPED_POINT_SHA256 = "db814bbdcc80d4b3adde68c2b087984f1aef6bfcb4229d58b53d3c7cc05a6fb9";

describe("light horizon ridge and crafted dots isolation", () => {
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

  it("recovers the expected dark-stripped vertex hash and isolates light-theme snapping and spacing fade", () => {
    const dark = POINT_VERTEX
      .replace(", uHome, uLight;", ", uHome;")
      .replace(/^  float ridge = [^;]+;\n/m, "")
      .replace(" * (1. + 0.75 * ridge);", ";");
    expect(createHash("sha256").update(dark).digest("hex")).toBe(DARK_STRIPPED_POINT_SHA256);
    expect(POINT_VERTEX).toContain("float spacingFade = smoothstep(3., 4., min(sX, sZ));");
    expect(POINT_VERTEX).toContain("float targetCss = mix(1.5, 1., distT) * (1. + .4 * crest);");
    expect(POINT_VERTEX).toContain("float snappedPx = max(1., floor(targetCss * uDpr + .5));");
    expect(POINT_VERTEX).toContain("float lightAlpha = mix(.55, .12, 1. - fog) * (1. + .4 * crest) * spacingFade * (1. - smoothstep(.35, .9, cr)) * uRunDim * uPointGain;");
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
