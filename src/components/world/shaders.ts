// SPDX-License-Identifier: GPL-3.0-only
// Terrain and lighting algorithms ported from the approved crystal-world concept.
import { WEATHER_FRONT, WEATHER_MIST } from "./weather";
import { GLYPH_PATH } from "./glyphConstellation";

// A GLSL float literal (GLSL ES has no implicit int-to-float conversion).
const glslFloat = (value: number) => (Number.isInteger(value) ? value.toFixed(1) : String(value));
const NOISE = `
float hash(vec2 p) {
  p = fract(p * vec2(123.34, 456.21));
  p += dot(p, p + 45.32);
  return fract(p.x * p.y);
}
float vn(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  f = f * f * (3. - 2. * f);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x),
             mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
}
float fbm(vec2 p) {
  float a = .5, s = 0.;
  for (int i = 0; i < 4; i++) { s += a * vn(p); p = p * 2.03 + vec2(17., 9.); a *= .5; }
  return s;
}`;

export const FULLSCREEN_VERTEX = `#version 300 es
out vec2 vUv;
void main() {
  vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
  vUv = p;
  gl_Position = vec4(p * 2. - 1., 0., 1.);
}`;

export const TERRAIN_FRAGMENT = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 o;
uniform sampler2D uPrev;
uniform float uCloud, uCloudClock, uGrey, uT, uProfile, uFront, uRingAmp, uBand, uPtrOn, uDecay, uN, uSpan;
uniform vec2 uPtr, uOrigin, uOffset, uSunXZ;
uniform mat4 uWeatherVP;
${WEATHER_FRONT}
${NOISE}
float H(vec2 p) {
  float n = fbm(p * .035 + vec2(uT * .006, 0.));
  float ridge = 1. - abs(2. * n - 1.);
  float farSide = 1. - smoothstep(-122., -48., p.y);
  float a = 1. + 9. * n * n + farSide * ridge * ridge * 25.
          + .5 * sin(dot(p, vec2(.13, .09)) + uT * .5);
  float m = 1. - smoothstep(8., 60., length((p - vec2(24., -16.)) * vec2(1., .8)));
  float b = m * m * (4. + pow(fbm(p * .05 + vec2(uT * .005, 3.)), 1.4) * 52.)
          + .25 * sin(dot(p, vec2(.1, .14)) + uT * .5) * m;
  float raw = mix(a, b, uProfile), fl = floor(raw);
  return fl + smoothstep(.82, 1., raw - fl);
}
void main() {
  vec2 p = ((floor(vUv * uN) + .5) / uN - .5) * uSpan + uOffset;
  float h = H(p), shadow = 0.;
  for (int i = 1; i <= 8; i++) {
    float d = float(i) * 2.6;
    shadow = max(shadow, smoothstep(0., 1.6, H(p + uSunXZ * d) - (h + d * .42)));
  }
  float pulse = exp(-pow(length(p - uPtr) / 4.5, 2.)) * uPtrOn;
  h += pulse * 1.5;
  float d0 = length(p - uOrigin);
  float ringBand = max(uBand, .5);
  if (uFront > 0. && uRingAmp > 0.) h += exp(-pow((d0 - uFront) / ringBand, 2.)) * (1. - smoothstep(ringBand * 1.5, ringBand * 2., abs(d0 - uFront))) * 3.2 * uRingAmp;
  float id = hash(floor(p) + .5);
  float ember = id > .994 ? pow(max(0., sin(uT * .3 + id * 900.)), 60.) * .5 : 0.;
  // Subtract two quantization steps so heat cannot stick after RGBA8 rounding.
  float heat = max(max(0., texture(uPrev, vUv).a * uDecay - 2. / 255.), max(pulse * .72, ember));
  float encoded = floor(clamp(h / 40., 0., 1.) * 65535.);
  float cloud = .42 + .58 * smoothstep(.36, .58, fbm(p * .022 + vec2(-uT * .022, uT * .008) + 4.));
  // The cast shadow drifts in the same direction and on the same clock as the sky.
  float ridge = mix(1.-smoothstep(-84.,-38.,p.y),smoothstep(4.,18.,h),uProfile);
  float shade = sin(p.x*.105+p.y*.066-uCloudClock*.22+cloud*2.);
  float cover = uCloud;
  if (cover > 0. && cover < 1.) {
    vec4 clip = uWeatherVP * vec4(p.x, h, p.y, 1.);
    cover = weatherFront(cover, .5 + .5 * clip.xy / max(.01, clip.w));
  }
  // Under a closed sky the patches run together into one even, duller light.
  cloud *= 1.-.62*ridge*cover*mix(smoothstep(-.25,.62,shade), .62, uGrey);
  cloud *= 1.-.26*uGrey;
  cloud *= mix(.5, 1., smoothstep(-34., 26., p.x));
  o = vec4(floor(encoded / 256.) / 255., mod(encoded, 256.) / 255., (1. - shadow) * cloud, heat);
}`;

// Shared by the voxel and point passes so both materials use the same boundary.
export const CRYSTAL_GLSL = `
uniform float uLat, uCry, uThaw, uBand, uEdge, uIsland, uMelt, uMask;
uniform float uRingAmp;
uniform vec2 uOrigin, uMeltAt;
float maskM(vec2 c) {
  float q = 1. - (length((c - vec2(24., -16.)) * vec2(1., .8)) - 14.) / 64.;
  return clamp(1. - uMask * (1. - smoothstep(0., 1., q)), 0., 1.);
}
float crystal(vec2 c, float heat, float m) {
  float d = length(c - uOrigin);
  float island = 1. - smoothstep(uIsland, uIsland + 10., d);
  float b = max(uEdge, .1);
  float front = uCry > 0. ? (1. - smoothstep(uCry - b, uCry, d)) * smoothstep(uThaw - b, uThaw, d) : 0.;
  float trail = smoothstep(.56, .7, heat) * .8;
  float core = uMask * m * m;
  float melt = uMelt * exp(-pow(length(c - uMeltAt) / 9., 2.));
  return mix(1., max(max(island, front), max(trail, core)) * (1. - melt), uLat);
}`;

export const SIMULATION_FRAGMENT = `#version 300 es
precision highp float;
layout(location=0) out vec4 oP;
layout(location=1) out vec4 oV;
uniform sampler2D uPos, uVel, uField, uGlyph;
uniform float uN, uS, uSpan, uTime, uDt, uInitialize;
uniform float uMorphStart, uMorphDur, uTransit, uMeltP, uPtrOn, uShockT, uRing;
uniform float uGlyphActive, uGlyphPull, uGlyphGlow, uGlyphDrop;
uniform vec2 uOffset, uPtr, uPtrVel, uMeltAtP, uShockAt, uOriginP;
float rnd(vec2 p) {
  p = fract(p * vec2(443.897, 441.423)); p += dot(p, p.yx + 19.19);
  return fract((p.x + p.y) * p.x);
}
vec3 abc(vec3 p, float t) {
  return vec3(sin(p.z + t * .13) + .43 * cos(p.y - t * .11),
    .7 * sin(p.x + t * .07) + cos(p.z + t * .05),
    .43 * sin(p.y - t * .09) + .7 * cos(p.x + t * .12));
}
// FX-12: a glyph particle's wall-clock flight from its terrain home to its glyph target and
// back (mirrored by glyphPathPosition() in glyphConstellation.ts). It reads only the director's
// envelope (g: gather fraction, f: fall fraction), never uDt, so the glyph locks exactly on its
// targets at the same moment at any frame rate and holds still through the whole hold.
vec3 glyphPath(vec3 home, vec3 target, float seed, float seed2, float g, float f) {
  float s = clamp((g - seed * ${glslFloat(GLYPH_PATH.departSpread)}) / ${glslFloat(GLYPH_PATH.travel)}, 0., 1.);
  float u = 1. - s;
  float e = 1. - u * u * u * (4. - 3. * u);
  vec3 p = mix(home, target, e);
  p.y += (${glslFloat(GLYPH_PATH.lift)} + ${glslFloat(GLYPH_PATH.liftSpread)} * seed2) * 4. * e * (1. - e);
  if (f > 0.) {
    float sink = ${glslFloat(GLYPH_PATH.sink)} * smoothstep(0., ${glslFloat(GLYPH_PATH.sinkSpan)}, f);
    float start = ${glslFloat(GLYPH_PATH.returnStart)} + ${glslFloat(GLYPH_PATH.returnSpread)} * seed;
    p = mix(target - vec3(0., sink, 0.), home, smoothstep(start, start + ${glslFloat(GLYPH_PATH.returnSpan)}, f));
  }
  return p;
}
void main() {
  ivec2 id = ivec2(gl_FragCoord.xy);
  vec2 uv = (vec2(id) + .5) / uS;
  vec2 site = (uv - .5) * uSpan + uOffset;
  vec4 f = texelFetch(uField, clamp(ivec2(uv * uN), ivec2(0), ivec2(int(uN) - 1)), 0);
  float h = (f.r * 255. * 256. + f.g * 255.) / 65535. * 40.;
  vec3 terrain = vec3(site.x, h + .62, site.y);
  // New tiers start on the current GPU terrain, never in a random scatter.
  if (uInitialize > .5) { oP = vec4(terrain, 0.); oV = vec4(0.); return; }
  vec4 P = texelFetch(uPos, id, 0), V = texelFetch(uVel, id, 0);
  float seed = rnd(uv), seed2 = rnd(uv + .37);
  float releaseAt = uMorphStart + (seed * .45 + uv.x * .55) * uMorphDur;
  float since = uTime - releaseAt;
  bool after = since >= 0.;
  float k = after ? 38. * smoothstep(.05, .75, since) : 38.;
  float flow = after ? uTransit * (1. - smoothstep(0., 1., since)) : 0.;
  float dm = length(P.xz - uMeltAtP);
  float hf = uMeltP * exp(-dm * dm / 81.);
  k *= 1. - .97 * hf; flow += hf * 42.;
  vec3 acc = (terrain - P.xyz) * k;
  acc += abc(P.xyz * .16 + vec3(seed, seed2, seed + seed2) * 6.2831, uTime) * flow;
  acc += vec3(-(P.z - uMeltAtP.y), 0., P.x - uMeltAtP.x) * hf * 3.;
  acc.y += hf * 14.;
  vec2 dp = P.xz - uPtr;
  float dd = length(dp), fp = exp(-dd * dd / 30.) * uPtrOn;
  vec2 n = dp / max(dd, .001);
  acc.xz += (n * 150. + vec2(-n.y, n.x) * 70. + uPtrVel * 5.) * fp;
  acc.y += fp * 80.;
  float st = uTime - uShockT;
  if (st > 0. && st < 1.8) {
    vec2 ds = P.xz - uShockAt; float l = length(ds);
    float e = exp(-pow((l - st * 42.) / 4.5, 2.)) * (1. - st / 1.8);
    acc.xz += ds / max(l, .001) * e * 520.; acc.y += e * 520.;
  }
  if (uRing > 0.) {
    float e = exp(-pow((length(site - uOriginP) - uRing) / 3.2, 2.));
    acc.y += e * 360. * (.4 + seed);
  }
  vec3 P0 = P.xyz;
  vec3 velocity = (V.xyz + acc * uDt) * exp(-6.5 * uDt);
  P.xyz += velocity * uDt;
  float gAlpha = 0., gHot = 0.;
  int gStride = max(1, int(uS) / 32);
  if (uGlyphActive > .5 && id.x % gStride == gStride / 2 && id.y % gStride == gStride / 2) {
    vec4 gTarget = texelFetch(uGlyph, clamp(id / gStride, ivec2(0), ivec2(31)), 0);
    if (gTarget.w > .001) {
      // The path owns the particle from gather to the end of the fall; an interrupt (pull 0)
      // hands it straight back to the terrain spring with the path's own velocity.
      float control = smoothstep(0., ${glslFloat(GLYPH_PATH.controlRamp)}, uGlyphPull);
      if (control > 0.) {
        vec3 held = mix(P.xyz, glyphPath(terrain, gTarget.xyz, seed, seed2, uGlyphPull, uGlyphDrop), control);
        if (uDt > 0.) velocity = (held - P0) / uDt;
        P.xyz = held;
      }
      gAlpha = clamp(uGlyphGlow * gTarget.w, 0., 1.);
      gHot = clamp(uGlyphGlow * (smoothstep(.35, .95, gTarget.w) * .48 + .12), 0., 1.);
    }
  }
  P.w = gAlpha;
  oP = P; oV = vec4(velocity, max(hf, gHot));
}`;

export const POINT_VERTEX = `#version 300 es
uniform sampler2D uPos, uVel, uField;
uniform mat4 uVP;
uniform vec3 uEye;
uniform vec2 uOffset, uCssSize;
uniform float uN, uS, uSpan, uDpr, uFogD, uRunDim, uFront, uPointGain, uHome, uLight;
// The intro's landing ring (0 for the launch frontier): the band's points swell and brighten.
uniform float uRingGlow;
uniform float uCloud, uLightning;
${CRYSTAL_GLSL}
${WEATHER_MIST}
out float vAlpha, vHot, vSoft;
float decH(vec4 fx) { return (fx.r * 255. * 256. + fx.g * 255.) / 65535. * 40.; }
// A stable per-point value in [0, 1) that decides which points a thinned stipple keeps.
float gridHash(ivec2 v) {
  uint h = uint(v.x) * 1664525u + uint(v.y) * 1013904223u;
  h ^= h >> 16; h *= 2246822519u; h ^= h >> 13; h *= 3266489917u; h ^= h >> 16;
  return float(h & 16777215u) / 16777216.;
}
void main() {
  ivec2 id = ivec2(gl_VertexID % int(uS), gl_VertexID / int(uS));
  vec4 P = texelFetch(uPos, id, 0), V = texelFetch(uVel, id, 0);
  vec2 uv = (vec2(id) + .5) / uS, c = (uv - .5) * uSpan + uOffset;
  ivec2 ci = clamp(ivec2(uv * uN), ivec2(0), ivec2(int(uN) - 1));
  vec4 f = texelFetch(uField, ci, 0);
  float h = decH(f);
  float cr = crystal(c, f.a, maskM(c)), speed = length(V.xyz), dist = length(P.xyz - uEye);
  float ridge = uLight * uHome * (1. - uMask) * (1. - P.w) * smoothstep(6., 18., h) * smoothstep(80., 130., dist);
  float fog = exp(-pow(dist / (uFogD * 1.12), 3.));
  float flying = smoothstep(.6, 3.5, length(P.xz - c));
  // Dark branch expression (must remain unchanged for dark-theme fidelity).
  float darkAlpha = (.42 + 1.47 * f.b * (.55 + .45 * smoothstep(3., 20., h))) * (1. + .5 * uHome * smoothstep(10., 26., h)) * (1. - smoothstep(.35, .9, cr));
  float veiled = uMist > 0. ? 1. - .86 * valleyMist(vec3(c.x, h, c.y), dist) * (1. - flying) : 1.;
  darkAlpha *= 1. + .8 * uLightning * smoothstep(6., 22., h);
  darkAlpha = min(max(darkAlpha, flying * .55) * fog * veiled * uRunDim * uPointGain, .85);
  float darkHot = clamp((speed - 7.) * .035 + V.w * 1.2, 0., 1.);
  float d0 = length(c - uOrigin);
  float ringLight = 0.;
  if (uFront > 0.) {
    float bandW = max(uBand, .5);
    float bandMask = (1. - smoothstep(bandW * 1.5, bandW * 2., abs(d0 - uFront))) * smoothstep(uThaw - bandW, uThaw, d0);
    darkHot = max(darkHot, exp(-pow((d0 - uFront) / bandW, 2.)) * bandMask * uRingAmp);
    ringLight = exp(-pow((d0 - uFront) / bandW, 2.)) * bandMask * uRingAmp * uRingGlow;
  }
  vec4 clipPos = uVP * vec4(P.xyz, 1.);
  float darkSize = uDpr * (1.15 + P.w * .9 + min(speed, 30.) * .035) * clamp(58. / max(dist, .001), mix(.72, 1.05, uHome), 2.7) * (1. + .45 * uHome * smoothstep(8., 26., h)) * (1. + 0.75 * ridge);
  if (uLight > .5) {
    // Light theme: crisp device-pixel-snapped round dots near the character, a stippled tone far away.
    ivec2 maxCi = ivec2(int(uN) - 1);
    float hR = decH(texelFetch(uField, min(ci + ivec2(1, 0), maxCi), 0));
    float hL = decH(texelFetch(uField, max(ci - ivec2(1, 0), ivec2(0)), 0));
    float hU = decH(texelFetch(uField, min(ci + ivec2(0, 1), maxCi), 0));
    float hD = decH(texelFetch(uField, max(ci - ivec2(0, 1), ivec2(0)), 0));
    float hMin = min(min(hR, hL), min(hU, hD));
    float hMax = max(max(hR, hL), max(hU, hD));
    float crest = (1. - P.w) * (1. - flying) * smoothstep(.25, .75, h - hMin) * (1. - smoothstep(.1, .5, hMax - h));
    float pitchW = uSpan / max(uS, 1.);
    vec2 viewHalf = max(uCssSize, vec2(2.)) * .5;
    vec2 ndc0 = clipPos.xy / max(clipPos.w, .001);
    vec4 pxN = uVP * vec4(P.xyz + vec3(pitchW, 0., 0.), 1.);
    float sX = length((pxN.xy / max(pxN.w, .001) - ndc0) * viewHalf);
    // Near ground: crisp round dots. Far terrain: the column tops stay as sparse crisp dots
    // (terrace contours, about one per 5 CSS px along a row), and every other point becomes
    // a soft low-ink splat. The splats merge into a tone, so the far ridge reads as a mass
    // against the sky, by aerial perspective, without dust, dashes or moire.
    float distT = clamp((dist - 25.) / 95., 0., 1.);
    float far = smoothstep(32., 70., dist);
    float crestKeep = 1. - smoothstep(sX / 3.5 * .75, sX / 3.5, gridHash(id));
    float crisp = 1. - far * (1. - step(.5, crest) * crestKeep);
    float shade = 1. - smoothstep(.35, .9, cr);
    float dotInk = mix(.5, .3, 1. - fog) * (1. + .4 * crest) * (1. + .5 * ridge);
    float hazeInk = .55 * (.4 + .6 * fog) * (1. + 1.4 * ridge) * (1. - flying);
    float targetCss = mix(mix(1.5, 1., distT) * (1. + .4 * crest), 3.5, 1. - crisp);
    float snappedPx = mix(max(1., floor(targetCss * uDpr + .5)), targetCss * uDpr, 1. - crisp);
    float lightAlpha = mix(hazeInk, dotInk, crisp) * shade * uRunDim * uPointGain;
    // Dark ink on paper grows denser where the same field dims bright points.
    lightAlpha *= 1. + uCloud * far * (1. - flying) * (.48 - .73 * f.b);
    lightAlpha *= veiled;
    // FX-12 glyph dots: both tones are the same pixel-snapped dot (like the icon's equal cells)
    // and differ only in ink and tint; the dots shrink as the glyph fades in and out.
    float glyphMix = smoothstep(.02, .12, P.w);
    float glyphPx = max(1., floor(mix(1.6, 3.8, smoothstep(.04, .4, P.w)) * uDpr + .5));
    float glyphAlpha = (.55 + .4 * P.w) * uRunDim * uPointGain;
    vSoft = (1. - crisp) * (1. - glyphMix);
    lightAlpha = max(lightAlpha, ringLight * .7 * shade);
    vAlpha = mix(clamp(lightAlpha, 0., .85), clamp(glyphAlpha, 0., .92), glyphMix) * uLat;
    vHot = clamp(V.w * mix(.45, .75, glyphMix), 0., 1.);
    if (uFront > 0.) {
      float bandW = max(uBand, .5);
      float bandMask = (1. - smoothstep(bandW * 1.5, bandW * 2., abs(d0 - uFront))) * smoothstep(uThaw - bandW, uThaw, d0);
      vHot = max(vHot, exp(-pow((d0 - uFront) / bandW, 2.)) * bandMask * uRingAmp);
    }
    vec2 devSize = max(uCssSize * uDpr, vec2(2.));
    if (clipPos.w > 0. && crisp > .5) {
      vec2 snappedNdc = (floor((ndc0 * .5 + .5) * devSize + .5) / devSize) * 2. - 1.;
      clipPos.xy = snappedNdc * clipPos.w;
    } else if (clipPos.w > 0. && glyphMix > .5) {
      vec2 snappedNdc = (floor((ndc0 * .5 + .5) * devSize + .5) / devSize) * 2. - 1.;
      clipPos.xy = snappedNdc * clipPos.w;
    }
    gl_Position = clipPos;
    gl_PointSize = mix(snappedPx, glyphPx, glyphMix);
    gl_PointSize *= 1. + .8 * ringLight * (1. - glyphMix);
  } else {
    vAlpha = mix(darkAlpha, .95, P.w) * uLat;
    vHot = darkHot;
    vSoft = 0.;
    gl_Position = clipPos;
    gl_PointSize = darkSize;
    // The intro's landing ring only (uRingGlow is 0 for the launch frontier): its
    // points swell and brighten, so the wave reads on the thin dark lattice.
    vAlpha = max(vAlpha, ringLight * .8 * fog * uLat);
    gl_PointSize *= 1. + 1.1 * ringLight;
  }
}`;

export const POINT_FRAGMENT = `#version 300 es
precision highp float;
in float vAlpha, vHot, vSoft;
out vec4 o;
uniform vec3 uAccent, uPoint, uAmbient;
uniform float uLight, uPaperInk;
void main() {
  float r = length(gl_PointCoord - .5);
  float d = uLight > .5 ? mix(1. - smoothstep(.38, .5, r), exp(-r * r * 14.) * (1. - smoothstep(.42, .5, r)), vSoft) : (1. - smoothstep(.3, .5, r));
  float alpha = d * vAlpha * mix(1., uPaperInk, uLight);
  if (alpha < .004) discard;
  vec3 lightInk = mix(uPoint, uAmbient, .35);
  vec3 color = mix(mix(uPoint, lightInk, uLight), uAccent, vHot);
  o = uLight > .5 ? vec4(color, alpha) : vec4(color * alpha * (1. + vHot), alpha);
}`;

export const VOXEL_VERTEX = `#version 300 es
layout(location=0) in vec3 aPos;
layout(location=1) in vec3 aNor;
uniform sampler2D uField;
uniform mat4 uVP;
uniform vec2 uOffset;
uniform float uN, uSpan, uFront, uCharge;
uniform float uLight;
uniform vec4 uFlip;
${CRYSTAL_GLSL}
out vec3 vN, vW, vL;
flat out vec2 vTurn;
out float vH, vM, vHeat, vLit, vChg, vIsland, vCr;
void main() {
  ivec2 id = ivec2(gl_InstanceID % int(uN), gl_InstanceID / int(uN));
  float row = float(id.y);
  bool turning = uFlip.w != 0.;
  if (turning) {
    int x = int(uFlip.x) + id.y;
    id = ivec2(uFlip.w > 0. ? x : int(uN) - 1 - x, id.x);
  }
  vec4 f = texelFetch(uField, id, 0);
  float h = (f.r * 255. * 256. + f.g * 255.) / 65535. * 40.;
  vec2 c = ((vec2(id) + .5) / uN - .5) * uSpan + uOffset;
  float m = maskM(c), cr = crystal(c, f.a, m);
  float crE = cr * cr * (3. - 2. * cr);
  float pitch = uSpan / uN;
  float s = mix(.13, .97, m * m) * pitch * mix(1., smoothstep(.03, .12, cr) * mix(.16, 1., crE), uLat);
  float depth = mix(s, mix(9., 3., uLat), m * mix(1., crE * crE * crE, uLat));
  vec3 p = vec3(c.x + aPos.x * s, aPos.y > 0. ? h : h - depth, c.y + aPos.z * s);
  vN = aNor; vL = aPos; vH = h; vM = m; vHeat = f.a; vLit = f.b; vCr = cr;
  float d = length(c - uOrigin);
  vTurn = vec2(0.);
  if (turning) {
    // Lock the whole island feather, even on solid where uIsland is zero.
    // Both Home cameras face -Z. Fade in only behind the character's seat.
    float lockRadius = max(20., uIsland + 10.);
    float weight = smoothstep(lockRadius, lockRadius + 14., d) * smoothstep(6., 24., uOrigin.y - c.y);
    // The back of each row rolls a little ahead of its nearer terraces.
    float delay = .14 * (float(id.y) + .5) / uN;
    float t = clamp((uFlip.y - row * uFlip.z - delay) / .86, 0., 1.);
    float reveal = weight * smoothstep(0., .24, t) * (1. - smoothstep(.72, 1., t));
    if (reveal <= 0.) { gl_Position = vec4(2., 2., 2., 1.); return; }

    float turn = smoothstep(0., 1., t);
    float angle = -uFlip.w * 3.14159265 * turn;
    float cs = cos(angle), sn = sin(angle);
    mat2 roll = mat2(cs, sn, -sn, cs);
    // A lattice ridge turns as individual points. Leave sky between them
    // even at the crest, where the solid terrain still has full faces.
    float side = pitch * mix(.56, .95, m) * reveal * mix(1., .36, uLat);
    vec3 cell = aPos * side;
    cell.xy = roll * cell.xy / (abs(cs) + abs(sn));
    float arc = 4. * turn * (1. - turn);
    p = vec3(c.x, h + pitch * 1.85 * arc * weight - .5 * side * cr, c.y) + cell;
    vN.xy = roll * aNor.xy;
    if (abs(aNor.x) > .5) vL.x = aPos.y;
    vCr = 1.;
    vTurn = vec2(reveal, turn);
  }
  vW = p;
  float isl = 1. - smoothstep(uIsland, uIsland + 10., d);
  vIsland = isl;
  vLit = max(vLit, mix(1.25, 1.1, uLight) * uLat * isl);
  float bandW = max(uBand, .5);
  float inBand = (1. - smoothstep(bandW * 1.5, bandW * 2., abs(d - uFront))) * smoothstep(uThaw - bandW, uThaw, d);
  vChg = uCharge * inBand * uRingAmp;
  if (uFront > 0.) vHeat = max(vHeat, uCharge * exp(-pow((d - uFront) / bandW, 2.)) * inBand * uRingAmp);
  gl_Position = uVP * vec4(p, 1.);
}`;

export const VOXEL_FRAGMENT = `#version 300 es
precision highp float;
in vec3 vN, vW, vL;
flat in vec2 vTurn;
in float vH, vM, vHeat, vLit, vChg, vIsland, vCr;
out vec4 o;
uniform vec3 uEye, uAccent, uSun, uHaze, uInk, uPoint, uAmbient, uWarm, uCold;
uniform float uExposure, uFogD, uDim, uLight, uLat, uPaperInk;
// The gate or the campfire on the island: its place, reach and strength.
uniform vec4 uStage;
uniform vec3 uStageTint;
uniform float uLightning;
${WEATHER_MIST}
void main() {
  float diff = max(dot(vN, uSun), 0.) * vLit;
  vec3 alb = mix(vec3(.26, .27, .28), vec3(1., .97, .9), smoothstep(4., 17., vH));
  alb = mix(uPoint * .62, alb, smoothstep(0., .35, vM));
  alb = max(alb, vec3(.6, .588, .552) * uLat * vIsland);
  vec3 col = alb * (vec3(.05, .06, .085) + vec3(2.5, 2.1, 1.62) * diff);
  col += alb * vec3(.03, .05, .08) * max(vN.z, 0.);
  if (vN.y > .5) col += smoothstep(.45, .5, max(abs(vL.x), abs(vL.z))) * .035 * (.2 + vLit);
  col *= uExposure;
  vec3 k = max(col - .8, 0.);
  vec3 sh = min(col, .8) + k / (1. + 5. * k);
  col = mix(sh, col, uLight);
  col = mix(col, col * .55 + uAccent * .3 * (.25 + vLit), vChg * .55);
  col = mix(col, uAccent * (1. + vHeat * 1.2), clamp(vHeat * 1.05, 0., 1.) * uDim);
  // On paper the solid world is a paper model lit from above: tops a step darker than
  // the page (about L* 85), warm sunlit sides (about L* 80), cool shaded sides (about
  // L* 70), and a faint crease along each top edge so the voxel grid reads. Ambient-
  // tinted fog replaces multiplicative dimming, with a lightness floor.
  float topEdge = smoothstep(.42, .5, max(abs(vL.x), abs(vL.z)));
  vec3 paperTop = mix(uInk, uPoint, (.14 + .06 * topEdge) * uPaperInk);
  vec3 sunlitSide = mix(mix(uInk, uWarm, .3 * uPaperInk), uPoint, .06 * uPaperInk);
  vec3 shadedSide = mix(mix(uInk, uCold, .3 * uPaperInk), uPoint, .2 * uPaperInk);
  float sideLight = smoothstep(0., .75, clamp(dot(vN, uSun), 0., 1.) * vLit);
  vec3 paper = mix(mix(shadedSide, sunlitSide, sideLight), paperTop, step(.5, vN.y));
  paper = mix(paper, uAccent, clamp(vHeat * .55 + vChg * .2, 0., .65) * uPaperInk);
  vec3 fogCol = mix(uInk, uAmbient, .30);
  float dimMix = clamp((1. - uExposure) / .7, 0., 1.) * .45;
  paper = mix(paper, fogCol, dimMix);
  paper = max(paper, vec3(150. / 255., 146. / 255., 142. / 255.));
  col = mix(col, paper, uLight);
  if (uStage.w > 0.) {
    vec2 away = uStage.xy - vW.xz;
    float reach = length(away) / uStage.z;
    vec2 towards = away / max(length(away), .01);
    float spill = uStage.w * exp(-reach * reach) * (.42 * max(vN.y, 0.) + .85 * max(dot(vN.xz, towards), 0.));
    col = mix(col + uStageTint * spill * .62, mix(col, uStageTint, min(.42, spill * .5)), uLight);
  }
  if (vTurn.x > 0.) {
    // A cool leading face, accent at the crest, then a warm trailing face.
    float crest = 1. - abs(2. * vTurn.y - 1.);
    vec3 enamel = mix(mix(uCold, uWarm, vTurn.y), uAccent, .12 + .48 * crest);
    enamel *= .68 + .46 * sideLight + .18 * max(vN.y, 0.);
    float rim = topEdge * max(vN.y, 0.) * .24;
    col = mix(col, mix(enamel, mix(uPoint, uInk, uLight), rim), vTurn.x * mix(.62, .46, uLight));
  }
  vec3 hazeOut = mix(uHaze, fogCol, uLight);
  float fog = (1. - exp(-pow(length(vW - uEye) / uFogD, 2.4))) * mix(.96, .88, uLight);
  float vis = max(smoothstep(.03, .12, vCr), 1. - uLat);
  col += uLightning * (.05 + .16 * max(vN.y, 0.)) * mix(uPoint, uAccent, .3) * (1. - uLight);
  if (uMist > 0.) {
    float bank = .92 * valleyMist(vW, length(vW - uEye)) * (1. - vIsland);
    hazeOut = mix(hazeOut, mix(hazeOut, uPoint, .16), bank * (1. - uLight));
    fog = max(fog, bank);
  }
  o = vec4(mix(hazeOut, mix(col, hazeOut, fog), vis), 1.);
}`;

export const SKY_FRAGMENT = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 o;
uniform vec3 uHaze, uInk, uPoint;
uniform float uHorizon, uDots, uDotPitch, uDotR, uCanvasH, uLight;
uniform vec4 uQuietBand;
uniform float uCloudCover, uCloudClock, uAspect, uFall, uFrost, uGrey, uMist, uLightning, uStrike;
uniform vec3 uAccent;
${WEATHER_FRONT}

// One row of columns, heaped up from a few overlapping mounds of different
// widths over a nearly flat base, like a cumulus built from blocks. The
// columns belong to the cloud, not to the screen, so its steps drift with it
// and never pop between cells. Returns coverage and the height left above.
float cloudHash(float n) { return mod(sin(n * 91.345) * 4758.5453, 1.); }
vec2 column(float x, float y, float kind) {
  float h = -9.;
  for (int i = 0; i < 5; i++) {
    float n = kind * 17. + float(i);
    float wide = 3.4 + 5.2 * cloudHash(n + .3);
    float u = (x - (float(i) - 2.) * 5.1 - 3.6 * (cloudHash(n) - .5)) / wide;
    h = max(h, sqrt(max(0., 1. - u * u)) * (wide * .62) * (1. - .16 * abs(float(i) - 2.)) - step(1., abs(u)) * 9.);
  }
  h = floor(h + .5 * cloudHash(floor(x * .5) + kind * 31.));
  // The base steps up towards both ends, in long runs rather than teeth.
  float base = -.5 - step(.55, cloudHash(floor(x * .22) + kind)) * step(3., h) + .5 * step(h, 1.);
  return vec2(smoothstep(base - .08, base + .08, y) * (1. - smoothstep(h - .08, h + .08, y)), h - y);
}
vec2 bank(vec2 p, float kind) {
  float x = floor(p.x), f = p.x - x;
  vec2 a = column(x, p.y, kind);
  float side = f < .5 ? -1. : 1.;
  vec2 b = column(x + side, p.y, kind);
  return mix(a, b, .5 * smoothstep(.42, .5, abs(f - .5)));
}
// A closed sky: long flat slabs of cloud laid over each other, with undersides
// that sag in steps. Returns the ink of the deck and the light on its underside.
vec2 deck(vec2 p) {
  float ink = 0., under = 0.;
  for (int i = 0; i < 4; i++) {
    float n = float(i), low = 6.2 - 2.3 * n;
    float x = p.x + 19. * n - uCloudClock * (.55 + .3 * n);
    float slab = floor(x / 2.2), sag = 2. * sin(slab * .19 + 2.1 * n) + 1.5 * sin(slab * .071 + n * n);
    float hang = floor(sag + 1.7 * cloudHash(slab + 7. * n) + .9 * cloudHash(floor(x / 7.) + 13. * n));
    float body = smoothstep(low - hang - .08, low - hang + .08, p.y);
    ink += body * (.36 - .055 * n);
    under = max(under, body * (1. - smoothstep(.4, 1.9, p.y - low + hang)));
  }
  return vec2(min(ink, 1.), under);
}
// Lightning built from the same blocks as the clouds: it steps down a cell at
// a time, wanders to one side and throws a single branch.
float bolt(vec2 p) {
  float seed = uStrike * 7.;
  float x = (.12 + .3 * cloudHash(seed)) * uAspect * 64.;
  float row = floor((8. - p.y) / 1.15), ink = 0., fork = 4. + floor(5. * cloudHash(seed + 2.)), arm = 0.;
  if (row < 0. || row > 27.) return 0.;
  for (float i = 0.; i <= row; i++) {
    x += floor(3. * cloudHash(seed + i * 1.7) - 1. + .35 * (cloudHash(seed + 5.) - .5)) * 1.05;
    if (i >= fork) arm += 1.05 * floor(.4 + 1.6 * cloudHash(seed + i * 2.3));
  }
  ink = 1. - smoothstep(.52, .62, abs(p.x - x));
  if (row >= fork && row < fork + 8.) ink = max(ink, .6 * (1. - smoothstep(.34, .44, abs(p.x - x - arm))));
  // It leaves the cloud without a hard end, and thins out towards the ground.
  return ink * smoothstep(-1., 4., row) * (1. - .7 * row / 27.);
}
void main() {
  float t = smoothstep(0., .5, vUv.y - uHorizon);
  float fogT = pow(t, .55);
  vec3 c = mix(uHaze, uInk, fogT);
  float a = mix(mix(.38, .28, uLight), .06, fogT);
  // Integer device-pixel pitch and a round dot; the edge is one device pixel
  // wide (the .5 radius margin), so DPR 1.25/1.5/2 keeps every dot round and
  // crisp instead of a fractional-cell diamond.
  vec2 p = vec2(gl_FragCoord.x, uCanvasH - gl_FragCoord.y);
  float pitch = max(uDotPitch, 1.);
  vec2 centre = (floor(p / pitch) + .5) * pitch;
  float dotMask = 1. - smoothstep(uDotR - .5, uDotR + .5, length(p - centre));
  // The page header is the calm band: every dot inside stays at 35% ink. The
  // fade runs outward from the measured rectangle, so the band edge never
  // brightens a dot that sits under the heading.
  float quiet = 1.;
  if (uQuietBand.z > uQuietBand.x && uQuietBand.w > uQuietBand.y) {
    float feather = 8.;
    float qx = smoothstep(uQuietBand.x - feather, uQuietBand.x, p.x)
      * (1. - smoothstep(uQuietBand.z, uQuietBand.z + feather, p.x));
    float qy = smoothstep(uQuietBand.y - feather, uQuietBand.y, p.y)
      * (1. - smoothstep(uQuietBand.w, uQuietBand.w + feather, p.y));
    quiet = mix(1., .35, qx * qy);
  }
  float d = dotMask * .2 * uDots * quiet * smoothstep(0., .2, vUv.y - .38);
  vec3 premul = c * a;
  if (uMist > 0.) {
    // Fog stands on the horizon in low, broken layers.
    vec2 low = (vUv - .5) * vec2(uAspect, 1.) * 64.;
    float layer = 0.;
    for (int i = 0; i < 3; i++) {
      float n = float(i), at = low.x * (.052 + .021 * n) - uCloudClock * (.030 + .022 * n) + 2.4 * n;
      float crest = 5.5 - 7. * n + 1.9 * sin(at) + 1.1 * sin(at * 2.3 + 1.3 * n);
      layer += (1. - smoothstep(crest - 1.5, crest + 5., low.y)) * smoothstep(crest - 19., crest - 3., low.y) * (.52 - .1 * n);
    }
    vec2 grit = mod(p, max(4., pitch * .31)) - max(4., pitch * .31) * .5;
    float speck = 1. - smoothstep(.10, .25, length(grit) / max(4., pitch * .31));
    float fogInk = uMist * quiet * min(1., layer) * mix(.30, .34, uLight) * mix(1., .8 + .7 * speck, min(1., uDots));
    premul = mix(premul, mix(uPoint, uHaze, mix(.28, .72, uLight)), fogInk);
    a += fogInk * (1. - a);
  }
  // Only the upper sky. Keep the pose controls, toolbar and text clear.
  // Both layers reuse the sky pass, including in the solid world.
  if (uCloudCover > 0. && vUv.y > .59 && vUv.y < .93) {
    vec2 sky = (vUv - vec2(.5, .75)) * vec2(uAspect, 1.) * 64.;
    // Three depths. A far bank is smaller, slower and fainter, and every
    // formation that drifts in is a different one.
    float nearX = sky.x + 63. - uCloudClock * 1.65, farX = sky.x + 22. - uCloudClock * .72;
    vec2 nearP = vec2(mod(nearX, 58.) - 29., sky.y + 3.4 * cloudHash(floor(nearX / 58.)) - 1.5) * 1.12;
    vec2 farP = vec2(mod(farX, 41.) - 20.5, sky.y + 5.2 - 2.6 * cloudHash(floor(farX / 41.) + 5.)) * 1.75;
    float nearKind = mod(floor(nearX / 58.), 7.), farKind = 9. + mod(floor(farX / 41.), 7.);
    vec2 front = bank(nearP * 1.28 + vec2(5., 1.6), nearKind + 20.), back = bank(nearP, nearKind);
    float nearCloud = max(front.x, back.x);
    float farCloud = bank(farP, farKind).x;
    float gap = smoothstep(.075, .185, abs(vUv.x - .62));
    // Wind catches the lit edge of each bank. The loose pixels travel
    // with the front and vanish at both endpoints, even on reversal.
    float cover = weatherFront(uCloudCover, vUv);
    float wet = weatherFront(uFall, vUv);
    float ice = weatherFront(uFrost, vUv);
    float edge = 4. * max(cover*(1.-cover), max(wet*(1.-wet), wet*ice*(1.-ice)));
    float veil = quiet * gap * smoothstep(.59, .68, vUv.y) * (1. - smoothstep(.82, .92, vUv.y));
    // The bright top breaks into the same stipple as the slopes. When
    // rendered on paper, keep the stronger ink on the underside instead.
    // Light catches the top two blocks of every step, front row first.
    float rim = max(back.x * (1. - smoothstep(.6, 2.6, back.y)) * (1. - .55 * front.x),
      front.x * (1. - smoothstep(.5, 2.2, front.y)));
    float crown = clamp(.55 * rim + .6 * smoothstep(-1., 5.5, nearP.y) + .1 * front.x, 0., 1.);
    float light = mix(crown, 1. - crown, uLight);
    float mass = nearCloud * (.12 + .125 * light) + farCloud * .095;
    float cell = max(4., pitch * .31);
    vec2 inCell = mod(p, cell) - cell * .5;
    float stipple = 1. - smoothstep(.10, .25, length(inCell) / cell);
    float grain = mix(1., .52 + 1.85 * stipple, min(1., uDots));
    float cloudInk = veil * cover * (mass * grain + .048 * smoothstep(.62, .79, vUv.y));
    vec3 lining = mix(uPoint, uInk, .32);
    vec3 tint = mix(uPoint, lining, (1. - light) * nearCloud);
    premul = mix(premul, tint, cloudInk);
    a += cloudInk * (1. - a);
    if (uGrey > 0.) {
      vec2 closed = deck(sky);
      float greyInk = uGrey * cover * quiet * smoothstep(.62, .70, vUv.y) * (1. - smoothstep(.84, .93, vUv.y))
        * (closed.x * mix(.27, .17, uLight) * grain + closed.y * mix(.07, .10, uLight));
      premul = mix(premul, mix(uPoint, uInk, mix(.36, .12, uLight)), greyInk);
      a += greyInk * (1. - a);
    }
    if (uLightning > 0.) {
      // The cloud lights up from inside, brightest over the strike.
      float reach = (sky.x - (.12 + .3 * cloudHash(uStrike * 7.)) * uAspect * 64.) / 34.;
      float lit = uLightning * quiet * exp(-reach * reach) * veil * (.10 + .55 * nearCloud + .4 * farCloud + .3 * stipple);
      premul = mix(premul, mix(uPoint, uAccent, mix(.25, .8, uLight)), min(lit, .62) * mix(1., .6, uLight));
      a += min(lit, .62) * mix(1., .6, uLight) * (1. - a);
    }
    if (edge > 0.) {
      float lane = floor(sky.y * 1.6);
      float slip = mod(lane * 7. + 2., 13.) / 13.;
      float gust = mod(sky.x - uCloudClock * (3. + slip) + 23.*slip, 24.) / 24.;
      float dash = smoothstep(.36 + .43 * slip, .98, gust) * (1. - smoothstep(.98, 1., gust));
      dash *= 1. - smoothstep(.04, .18, abs(mod(sky.y * 1.6, 1.) - .5));
      float gleam = veil * edge * (.12 + .26 * nearCloud + .40 * dash + .32 * stipple);
      premul = mix(premul, mix(uPoint, uAccent, .65), gleam);
      a += gleam * (1. - a);
    }
  }
  if (uLightning > .02) {
    float struck = bolt((vUv - vec2(.5, .75)) * vec2(uAspect, 1.) * 64.) * smoothstep(.02, .5, uLightning) * quiet;
    premul = mix(premul, mix(uPoint, uAccent, mix(.18, .85, uLight)), struck * .9);
    a += struck * .9 * (1. - a);
  }
  float outA = clamp(a + d * (1. - a), 0., 1.);
  vec3 outRgb = mix(premul + uPoint * d, premul * (1. - d) + uPoint * d, uLight);
  o = vec4(outRgb, outA);
}`;

export const THRESHOLD_FRAGMENT = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 o;
uniform sampler2D uTex;
void main() {
  vec3 c = texture(uTex, vUv).rgb;
  o = vec4(c * smoothstep(.6, .82, max(c.r, max(c.g, c.b))), 1.);
}`;

export const BLUR_FRAGMENT = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 o;
uniform sampler2D uTex;
uniform vec2 uDir;
void main() {
  vec3 c = texture(uTex, vUv).rgb * .227;
  c += (texture(uTex, vUv + uDir * 1.38).rgb + texture(uTex, vUv - uDir * 1.38).rgb) * .316;
  c += (texture(uTex, vUv + uDir * 3.23).rgb + texture(uTex, vUv - uDir * 3.23).rgb) * .07;
  o = vec4(c, 1.);
}`;

export const COMPOSITE_FRAGMENT = `#version 300 es
precision highp float;
in vec2 vUv;
out vec4 o;
uniform sampler2D uTex, uBloom;
uniform float uAmt, uFlash;
float dither(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
void main() {
  vec4 scene = texture(uTex, vUv);
  vec3 bloom = texture(uBloom, vUv).rgb * uAmt;
  vec3 c = (scene.rgb + bloom) * (1. + uFlash);
  float bloomA = clamp(max(bloom.r, max(bloom.g, bloom.b)), 0., 1.);
  float a = clamp(max(scene.a + bloomA * (1. - scene.a), max(c.r, max(c.g, c.b))), 0., 1.);
  c += (dither(gl_FragCoord.xy) - .5) / 255. * a;
  o = vec4(clamp(c, 0., a), a);
}`;
