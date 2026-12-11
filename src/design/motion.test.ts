// SPDX-License-Identifier: GPL-3.0-only
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parse, type AtRule, type Rule } from "postcss";
import { describe, expect, it } from "vitest";
import { MOTION, resolveMotionTier, pageVariants, motionDuration, identityTransition, sectionTransition } from "./motion";

type SpringTuning = { stiffness: number; damping: number };
type MotionSprings = { identity: SpringTuning; section: SpringTuning; press: SpringTuning };
type MotionWorld = { settleMs: number; settleRate: number };
interface SpringTokenCurve {
  stiffness: number;
  sourceDamping: number;
  damping: number;
  durationMs: number;
  peak: number;
  values: number[];
}
type MotionTimings = Record<string, string>;
interface SpringGenerator {
  START_MARKER: string;
  END_MARKER: string;
  SPRING_TOKEN_SOURCES: { token: string; path: string[]; fallback: string }[];
  TIMING_TOKEN_SOURCES: { token: string; path: string[]; scale: number; unit: string; calm?: boolean }[];
  readMotionSprings(source: string, filename?: string): MotionSprings;
  readMotionTimings(source: string, filename?: string): MotionTimings;
  readMotionWorld(source: string, filename?: string): MotionWorld;
  computeSpringToken(spring: SpringTuning): SpringTokenCurve;
  buildSpringTokenBlock(springs: MotionSprings, timings: MotionTimings, world: MotionWorld): string;
  extractSpringTokenBlock(css: string): string;
  checkSpringTokens(css: string, springs: MotionSprings, timings: MotionTimings, world: MotionWorld): string[];
}

// The generator is a plain Node ESM build script without a declaration file.
// @ts-ignore
import * as springEasingModule from "../../scripts/generate-spring-easing.mjs";
const springEasing = springEasingModule as unknown as SpringGenerator;

const designDirectory = fileURLToPath(new URL(".", import.meta.url));
const sourceDirectory = fileURLToPath(new URL("..", import.meta.url));
const tokensCss = readFileSync(join(designDirectory, "tokens.css"), "utf8");
const motionSource = readFileSync(join(designDirectory, "motion.ts"), "utf8");

function sourceFiles(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return sourceFiles(path);
    return /\.(css|tsx?)$/.test(entry.name) && !/\.test\./.test(entry.name) ? [path] : [];
  });
}

function declarations(css: string, name: string): string[] {
  return [...css.matchAll(new RegExp(`--${name}:\\s*([^;]+);`, "g"))].map(match => match[1].trim());
}

function linearValues(css: string, token: string): number[] {
  const value = declarations(css, `ease-spring-${token}`).find(declaration => declaration.startsWith("linear("));
  if (!value) throw new Error(`Missing linear() value for --ease-spring-${token}`);
  return value.slice("linear(".length, -1).split(",").map(point => Number(point.trim()));
}

// The generated block's rules keyed by selector (outside @supports and @media),
// with each rule's declarations. The full tier is the plain :root rule.
function generatedRules(css: string): Map<string, Map<string, string>> {
  const rules = new Map<string, Map<string, string>>();
  parse(springEasing.extractSpringTokenBlock(css)).walkRules((rule: Rule) => {
    const parent = rule.parent;
    const scope = parent?.type === "atrule" ? `@${(parent as AtRule).name} ${(parent as AtRule).params} ` : "";
    const declarations = new Map<string, string>();
    rule.walkDecls((declaration) => { declarations.set(declaration.prop, declaration.value); });
    rules.set(scope + rule.selector.replace(/\s+/g, " "), declarations);
  });
  return rules;
}

function cssDurations() {
  const root = generatedRules(tokensCss).get(":root")!;
  const resolve = (name: string): number | null => {
    const direct = /^(\d+(?:\.\d+)?)ms$/.exec(root.get(name) ?? "");
    return direct ? Number(direct[1]) : null;
  };
  return { resolve };
}

describe("CSS ↔ TypeScript motion durations", () => {
  it("derives every motion duration token from the single MOTION table", () => {
    const { resolve } = cssDurations();
    const pairs = [
      ["--duration-exit", MOTION.duration.exit],
      ["--duration-fast", MOTION.duration.content],
      ["--duration-normal", MOTION.duration.enter],
      ["--duration-slow", MOTION.duration.slow],
    ] as const;
    for (const [token, seconds] of pairs)
      expect(resolve(token), token).toBe(Math.round(seconds * 1000));
  });

  it("derives the effect, highlight and overlay tokens from MOTION as well", () => {
    const { resolve } = cssDurations();
    expect(resolve("--duration-theme-wave")).toBe(Math.round(MOTION.duration.themeWave * 1000));
    expect(resolve("--duration-sweep")).toBe(MOTION.sweepMs);
    expect(resolve("--duration-highlight")).toBe(Math.round(MOTION.duration.highlight * 1000));
    expect(resolve("--duration-morph")).toBe(MOTION.launch.morphMs);
    expect(resolve("--duration-ambient")).toBe(Math.round(MOTION.duration.ambient * 1000));
    const root = generatedRules(tokensCss).get(":root")!;
    expect(root.get("--overlay-offset")).toBe(`${MOTION.overlay.offset}px`);
    expect(root.get("--overlay-offset-menu")).toBe(`${MOTION.overlay.menuOffset}px`);
    expect(Number(root.get("--overlay-scale"))).toBe(MOTION.overlay.scale);
    // Durations are written only by the generator: no hand-written duplicate outside it.
    const outside = tokensCss.replace(springEasing.extractSpringTokenBlock(tokensCss), "");
    expect(outside).not.toMatch(/--(?:duration-(?:exit|fast|normal|slow|theme-wave|sweep|highlight|morph|ambient|world)|overlay-(?:offset|scale)[\w-]*)\s*:/);
    expect(outside).not.toMatch(/--ease-world\s*:/);
  });

  it("retires the menu enter/exit aliases in favour of the content and exit steps (DL-01)", () => {
    expect(Object.keys(MOTION.duration)).not.toContain("menuEnter");
    expect(Object.keys(MOTION.duration)).not.toContain("menuExit");
    expect(Object.keys(MOTION)).not.toContain("menu");
    expect(tokensCss).not.toMatch(/--duration-menu-(?:enter|exit)\s*:/);
    const aliases = sourceFiles(sourceDirectory).filter(file => /--menu-(?:enter|exit)\b|\bmenu(?:Enter|Exit)\b/.test(readFileSync(file, "utf8")));
    expect(aliases).toEqual([]);
  });
});

describe("frontend motion policy", () => {
  const full = { effects: "full" as const, reducedMotion: false, reducedTransparency: false, highContrast: false };
  it("keeps the scene policy separate from opacity and layout policy", () => {
    expect(resolveMotionTier(full)).toEqual({ tier: "full", sceneStatic: false });
    expect(resolveMotionTier({ ...full, effects: "lite" })).toEqual({ tier: "fade", sceneStatic: true });
    expect(resolveMotionTier({ ...full, reducedTransparency: true })).toEqual({ tier: "fade", sceneStatic: false });
    expect(resolveMotionTier({ ...full, reducedMotion: true })).toEqual({ tier: "none", sceneStatic: true });
    expect(resolveMotionTier({ ...full, highContrast: true })).toEqual({ tier: "none", sceneStatic: true });
  });
  it("has a single source for page, lens, drill and camera vocabulary", () => {
    expect(MOTION.duration).toMatchObject({ exit: .08, enter: .18, content: .14, slow: .24 });
    expect(MOTION.lens.x).toMatchObject({ stiffness: 340, damping: 30, pressedDamping: 34 });
    expect(MOTION.identity).toEqual({ stiffness: 380, damping: 36 });
    expect(MOTION.camera).toEqual({ stiffness: 36, damping: 12 });
  });
  it("centralizes notification dwell times and the free cursor radius", () => {
    expect(MOTION.toast).toMatchObject({ dwellMs: 5000, errorDwellMs: 11000 });
    expect(MOTION.cursor).toMatchObject({ radiusPx: 18 });
  });
  it("keeps one world settle vocabulary and the launch/starting world beats", () => {
    expect(MOTION.world).toMatchObject({
      frontGrowMs: 420, flashAttackMs: 90, settleMs: 1250, settleRate: 2.4,
      startingBreathMs: 1200,
    });
    // The rate really is the 95% point the choreography quotes.
    expect(Math.exp(-MOTION.world.settleRate * MOTION.world.settleMs / 1000)).toBeCloseTo(.05, 3);
    // The console pulse and the world breath are one token in time.
    expect(MOTION.launch.startingPulseMs).toBe(MOTION.world.startingBreathMs);
  });
  it("returns production durations and springs independently of the test runner", () => {
    for (const tier of ["full", "fade"] as const) {
      expect(motionDuration(tier, "enter")).toBe(.18);
      expect(motionDuration(tier, "exit")).toBe(.08);
      expect(pageVariants(tier, false).ready.transition.duration).toBe(.18);
      expect(pageVariants(tier, false).exit(1).transition.duration).toBe(.08);
    }
    expect(identityTransition("full")).toEqual({ type: "spring", stiffness: 380, damping: 36 });
    expect(sectionTransition("full")).toEqual({ type: "spring", stiffness: 420, damping: 38 });
    expect(identityTransition("fade")).toEqual({ duration: .14, ease: [.23, 1, .32, 1] });
    expect(identityTransition("none")).toEqual({ duration: 0, ease: [.23, 1, .32, 1] });
    expect(sectionTransition("fade")).toEqual({ duration: 0 });
    expect(sectionTransition("none")).toEqual({ duration: 0 });
  });
  it("starts content from the selected navigation side and keeps home still", () => {
    expect(pageVariants("full", false).enter(1)).toMatchObject({ opacity: 0, x: 10, scale: 1.012 });
    expect(pageVariants("full", false).enter(-1)).toMatchObject({ opacity: 0, x: -10, scale: 1.012 });
    expect(pageVariants("full", true).enter(1)).toMatchObject({ opacity: 1, x: 0, scale: 1 });
    expect(pageVariants("full", false).exit(-1)).toMatchObject({ opacity: 0, x: 6, scale: .985 });
    // Fade and none tiers only fade.
    expect(pageVariants("fade", false).enter(1)).toMatchObject({ x: 0, scale: 1 });
    expect(pageVariants("full", false).ready).toMatchObject({ opacity: 1, x: 0, scale: 1 });
  });
  it("accelerates content out while keeping its arrival ease-out", () => {
    for (const tier of ["full", "fade"] as const) {
      const variants = pageVariants(tier, false);
      expect(variants.exit(1).transition.ease).toEqual([.4, 0, 1, 1]);
      expect(variants.ready.transition.ease).toEqual([.23, 1, .32, 1]);
    }
  });
  it.each(["full", "fade", "none"] as const)("keeps home glass opaque throughout every %s page transition", (tier) => {
    const variants = pageVariants(tier, true);
    expect(variants.ready).toMatchObject({ opacity: 1, x: 0, scale: 1, transition: { duration: 0 } });
    for (const direction of [-1, 1]) {
      expect(variants.enter(direction)).toEqual({ opacity: 1, x: 0, scale: 1 });
      expect(variants.exit(direction)).toMatchObject({ opacity: 1, x: 0, scale: 1, transition: { duration: 0 } });
    }
  });
  it("fades flat Lite content, keeps its home glass stable and makes reduced motion immediate", () => {
    expect(pageVariants("fade", false).enter(1)).toMatchObject({ opacity: 0, x: 0, scale: 1 });
    expect(pageVariants("fade", true).enter(1)).toMatchObject({ opacity: 1, x: 0, scale: 1 });
    for (const home of [false, true]) {
      expect(pageVariants("none", home).exit(1)).toMatchObject({ opacity: 1, x: 0, scale: 1 });
    }
    expect(motionDuration("none", "enter")).toBe(0);
  });
});

describe("spring easing tokens", () => {
  const springs = springEasing.readMotionSprings(motionSource);
  const timings = springEasing.readMotionTimings(motionSource);
  const world = springEasing.readMotionWorld(motionSource);
  const block = springEasing.buildSpringTokenBlock(springs, timings, world);

  it("reads the shared spring parameters straight from motion.ts", () => {
    expect(springs).toEqual({
      identity: MOTION.identity,
      section: MOTION.section,
      press: MOTION.lens.press,
    });
  });

  it("keeps tokens.css in lockstep with motion.ts", () => {
    expect(springEasing.checkSpringTokens(tokensCss, springs, timings, world)).toEqual([]);
    expect(springEasing.extractSpringTokenBlock(tokensCss).replace(/\r\n/g, "\n")).toBe(block);
    const changed = { ...springs, identity: { ...springs.identity, stiffness: springs.identity.stiffness + 10 } };
    expect(springEasing.checkSpringTokens(tokensCss, changed, timings, world)).not.toEqual([]);
    expect(springEasing.buildSpringTokenBlock(changed, timings, world)).not.toBe(block);
    // A duration edited in MOTION fails the check until the block is regenerated.
    const slower = springEasing.readMotionTimings(motionSource.replace("exit: .08,", "exit: .09,"));
    expect(slower["duration-exit"]).toBe("90ms");
    expect(springEasing.checkSpringTokens(tokensCss, springs, slower, world)).not.toEqual([]);
    // The world settle constants are read from the same table as the springs.
    const quicker = springEasing.readMotionWorld(motionSource.replace("settleRate: 2.4,", "settleRate: 2.6,"));
    expect(quicker.settleRate).toBe(2.6);
    expect(springEasing.checkSpringTokens(tokensCss, springs, timings, quicker)).not.toEqual([]);
  });

  it("reads every timing token straight from motion.ts", () => {
    expect(timings).toMatchObject({
      "duration-exit": "80ms", "duration-fast": "140ms", "duration-normal": "180ms", "duration-slow": "240ms",
      // The theme wave token carries the 240 ms the View Transition has run since it was calmed.
      "duration-theme-wave": "240ms", "duration-sweep": "360ms", "duration-highlight": "1500ms",
      "duration-morph": "160ms", "duration-ambient": "450ms", "duration-world": "1250ms",
      "overlay-offset": "8px", "overlay-offset-menu": "4px", "overlay-scale": "0.98",
    });
    expect(Object.keys(timings)).toEqual(springEasing.TIMING_TOKEN_SOURCES.map(source => source.token));
  });

  it("writes the world settle duration and the exact exponential linear() curve from MOTION", () => {
    expect(MOTION.world.settleMs).toBe(1250);
    expect(MOTION.world.settleRate).toBe(2.4);
    expect(world).toEqual({ settleMs: 1250, settleRate: 2.4 });
    const root = generatedRules(tokensCss).get(":root")!;
    expect(root.get("--duration-world")).toBe("1250ms");
    expect(root.get("--ease-world")).toBe("cubic-bezier(0.22, 1, 0.36, 1)");
    const enhanced = generatedRules(tokensCss).get('@supports (transition-timing-function: linear(0, 1)) :root')!;
    const curve = enhanced.get("--ease-world")!;
    expect(curve).toMatch(/^linear\(/);
    const values = curve.slice("linear(".length, -1).split(",").map(point => Number(point.trim()));
    expect(values).toHaveLength(17);
    expect(values[0]).toBe(0);
    expect(values.at(-1)).toBe(1);
    const total = 1 - Math.exp(-MOTION.world.settleRate * (MOTION.world.settleMs / 1000));
    values.forEach((value, index) => {
      const progress = index / (values.length - 1);
      expect(value).toBeCloseTo((1 - Math.exp(-MOTION.world.settleRate * (MOTION.world.settleMs / 1000) * progress)) / total, 3);
    });
    expect(world).toEqual(springEasing.readMotionWorld(motionSource));
    expect(block).toContain("--ease-world: linear(");
  });

  it("commits a cubic-bezier fallback before every linear() curve", () => {
    const supportsAt = block.indexOf("@supports (transition-timing-function: linear(0, 1))");
    expect(supportsAt).toBeGreaterThan(block.indexOf(":root {"));
    const fallbackRoot = block.slice(block.indexOf(":root {"), supportsAt);
    const enhancedRoot = block.slice(supportsAt, block.indexOf("/* One motion-tier source", supportsAt));
    for (const { token } of springEasing.SPRING_TOKEN_SOURCES) {
      const fallbackAt = block.indexOf(`--ease-spring-${token}: cubic-bezier(`);
      const linearAt = block.indexOf(`--ease-spring-${token}: linear(`);
      expect(fallbackAt, `${token} needs a cubic-bezier fallback`).toBeGreaterThan(-1);
      expect(linearAt, `${token} needs a linear() enhancement`).toBeGreaterThan(fallbackAt);
      expect(fallbackRoot).toContain(`--ease-spring-${token}: cubic-bezier(`);
      expect(fallbackRoot).not.toContain("linear(");
      expect(enhancedRoot).toContain(`--ease-spring-${token}: linear(`);
    }
  });

  it("bounds every sampled curve to the motion budget", () => {
    for (const tuning of [springs.identity, springs.section, springs.press]) {
      const curve = springEasing.computeSpringToken(tuning);
      expect(curve.values).toHaveLength(32);
      expect(curve.values[0]).toBe(0);
      expect(curve.values.at(-1)).toBe(1);
      expect(Math.max(...curve.values)).toBeLessThanOrEqual(1.02);
      expect(Math.min(...curve.values)).toBeGreaterThanOrEqual(0);
      expect(curve.durationMs).toBeGreaterThan(0);
      expect(curve.durationMs).toBeLessThanOrEqual(300);
      expect(curve.durationMs % 10).toBe(0);
    }
    const press = springEasing.computeSpringToken(springs.press);
    expect(press.damping).toBeGreaterThan(springs.press.damping);
    expect(press.peak).toBeGreaterThan(1.005);
    expect(press.peak).toBeLessThanOrEqual(1.02);
  });

  it("writes the committed curves with their generated durations", () => {
    const curves: Record<string, ReturnType<SpringGenerator["computeSpringToken"]>> = {
      enter: springEasing.computeSpringToken(springs.identity),
      section: springEasing.computeSpringToken(springs.section),
      press: springEasing.computeSpringToken(springs.press),
    };
    for (const { token } of springEasing.SPRING_TOKEN_SOURCES) {
      expect(declarations(block, `duration-spring-${token}`)[0]).toBe(`${curves[token].durationMs}ms`);
      expect(linearValues(block, token)[0]).toBe(0);
      expect(linearValues(block, token).at(-1)).toBe(1);
      expect(Math.max(...linearValues(block, token))).toBeLessThanOrEqual(1.02);
    }
  });

  it("drops springs to the flat ease-out and zero-duration tiers from the one motion-tier attribute", () => {
    // DL-01: the tiers key off data-motion-tier on <html> only, not the four
    // separate accessibility attributes.
    expect(block).not.toMatch(/\[data-(?:effects|reduced-motion|reduced-transparency|high-contrast)/);
    const rules = generatedRules(tokensCss);
    const calm = rules.get(':root:is([data-motion-tier="fade"], [data-motion-tier="none"])')!;
    const none = rules.get(':root[data-motion-tier="none"]')!;
    const firstFrame = rules.get('@media (prefers-reduced-motion: reduce) :root:not([data-motion-tier])')!;
    expect(calm && none && firstFrame).toBeTruthy();
    const durationTokens = springEasing.TIMING_TOKEN_SOURCES.filter(source => source.token.startsWith("duration-"));
    for (const { token } of springEasing.SPRING_TOKEN_SOURCES) {
      // Fade keeps its short transitions on the flat ease-out curve.
      expect(calm.get(`--ease-spring-${token}`)).toBe("var(--ease-out)");
      expect(calm.has(`--duration-spring-${token}`)).toBe(false);
      expect(none.get(`--duration-spring-${token}`)).toBe("0s");
      expect(firstFrame.get(`--ease-spring-${token}`)).toBe("var(--ease-out)");
      expect(firstFrame.get(`--duration-spring-${token}`)).toBe("0s");
    }
    for (const source of durationTokens) {
      const tier = source.calm ? calm : none;
      expect(tier.get(`--${source.token}`), source.token).toBe("0s");
      expect(firstFrame.get(`--${source.token}`), source.token).toBe("0s");
    }
    // Fade turns off only the sweep and the theme wave; it keeps everyday durations.
    expect([...calm.keys()].filter(name => name.startsWith("--duration-")).sort())
      .toEqual(["--duration-sweep", "--duration-theme-wave"]);
  });

  it("uses the spring tokens in the full-tier CSS transitions", () => {
    const controlsCss = readFileSync(join(designDirectory, "controls.css"), "utf8");
    const overlaysCss = readFileSync(join(designDirectory, "overlays.css"), "utf8");
    expect(controlsCss).toMatch(/\.vx-button\s*\{[^}]*transform var\(--duration-spring-press\) var\(--ease-spring-press\)/);
    expect(overlaysCss).toMatch(/\.vx-anchored-popup\[data-present="true"\] > \.vx-overlay-motion\s*\{[^}]*--duration-overlay:\s*var\(--duration-fast\);[^}]*--ease-overlay:\s*var\(--ease-spring-enter\);/);
  });

  it("gives toasts a calm 240 ms ease-out entrance on every tier", () => {
    const overlaysCss = readFileSync(join(designDirectory, "overlays.css"), "utf8");
    const toast = /\.vx-toast-host \.vx-overlay-motion\[data-present="true"\]\s*\{[^}]*--duration-overlay:\s*var\(--duration-slow\);[^}]*--ease-overlay:\s*var\(--ease-out\);/;
    expect(overlaysCss).toMatch(toast);
    // The generic overlay entrance (dialogs, anchored popups) keeps its spring.
    expect(overlaysCss).toMatch(/\.vx-overlay-motion:is\(\[open\], \[data-present="true"\]\),\s*\.vx-anchored-popup\[data-present="true"\] > \.vx-overlay-motion\s*\{[^}]*--ease-overlay:\s*var\(--ease-spring-enter\);/);
  });

  it("never writes spring tokens to the runtime root", () => {
    const writers = sourceFiles(sourceDirectory).filter(file => /\.(ts|tsx)$/.test(file)).filter(file => {
      const text = readFileSync(file, "utf8");
      return /setProperty\(\s*["'`]--(?:ease|duration)-spring-/.test(text)
        || /["'`]--(?:ease|duration)-spring-[^"'`]*["'`]\s*:/.test(text);
    });
    expect(writers).toEqual([]);
  });
});

describe("combined effect system constants", () => {
  it("locks the shared sweep, flight, trail and ignition values", () => {
    expect(MOTION.launch.igniteMs).toBe(260);
    expect(MOTION.sweepMs).toBe(360);
    expect(MOTION.flightMs).toBe(420);
    expect(MOTION.trailCooldownMs).toBe(400);
    expect(MOTION.trailMaxDots).toBe(10);
  });
});
