// SPDX-License-Identifier: GPL-3.0-only
import { chromium, expect, test, type Page } from "@playwright/test";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { openLayerPage } from "./helpers/navigation";
import { installLauncherFixture } from "./fixtures";
import { selectValue } from "./select-helpers";
import { captureTextContrast, type ContrastTarget, type WorldContrastReport } from "./helpers/world-contrast-probe";
import { captureIntroOnLoad } from "./helpers/world-intro-compositor";
import { expectAnimationSelectorShown } from "./helpers/home-selector";
import { installWorldResourceProbe, snapshotWorldResources, type WorldResourceSnapshot } from "./helpers/world-resource-probe";
import { decodePng } from "./helpers/glass-pixel-probe.mjs";
import { worldAppearanceMetrics } from "./helpers/world-appearance";
import { captureAppearanceSeries, excludeAmbientLight } from "./helpers/world-appearance-capture";
import { captureAmbientSilhouetteSweep, type AmbientSilhouetteSweep } from "./helpers/ambient-silhouette-sweep";
import { loadAppearanceBudget as appearanceBudget } from "./helpers/world-appearance-budget";
import { installWorldUniformProbe } from "./helpers/world-uniform-probe";
import { evidenceDirectory } from "./helpers/evidence-directory";

const evidence = evidenceDirectory("world-acceptance");

const appearanceTest = test.extend({
  context: async ({ baseURL }, use) => {
    const browser = await chromium.launch({ channel: "chromium", args: ["--use-angle=d3d11"] });
    const context = await browser.newContext({ baseURL, deviceScaleFactor: 1 });
    try { await use(context); } finally { await context.close(); await browser.close(); }
  },
});

appearanceTest.beforeEach(async ({ page }) => { await installWorldUniformProbe(page); });

/** Observe the actual renderer, independently of fixture settings. */
async function expectWorldAppearance(page: Page, theme: string, scene: string) {
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await expect(page.locator(".world-scene")).toHaveAttribute("data-world-scene", scene);
}

type AppearanceMedians = Awaited<ReturnType<typeof captureAppearanceSeries>>["medians"];
type NumericAppearanceCheck = { id: string; value: number; rule: string; pass: boolean };

/** R3-4: the same approved light-horizon gates apply to both acceptance groups. */
function lightHorizonChecks(measured: AppearanceMedians): NumericAppearanceCheck[] {
  return [
    { id: "silhouette-delta-l", value: measured.silhouetteDeltaL, rule: "-14 <= silhouetteDeltaL <= -5",
      pass: measured.silhouetteDeltaL >= -14 && measured.silhouetteDeltaL <= -5 },
    { id: "silhouette-tiles", value: measured.silhouetteTiles, rule: "silhouetteTiles >= 0.50",
      pass: measured.silhouetteTiles >= .5 },
    { id: "silhouette-far-p05", value: measured.silhouetteFarP05, rule: "silhouetteFarP05 >= 45",
      pass: measured.silhouetteFarP05 >= 45 },
    { id: "sky-offset", value: measured.skyOffset, rule: "abs(skyOffset) <= 1",
      pass: Math.abs(measured.skyOffset) <= 1 },
    { id: "lower-white", value: measured.lowerWhiteFraction, rule: "normal lower-world white <0.001",
      pass: measured.lowerWhiteFraction < .001 },
  ];
}

/** The sweep reached every phase it set out to measure, through the page's own controller. */
function ambientSweepChecks(sweep: AmbientSilhouetteSweep): NumericAppearanceCheck[] {
  return [
    { id: "ambient-sweep-orbit", value: sweep.orbitSpanMs, rule: `every ${sweep.stepMs}ms over 0..${sweep.orbitSpanMs}ms, the longest drift orbit (6 s and 92 s included)`,
      pass: sweep.orbitCovered && sweep.frames.some(frame => frame.timeMs === 6000) && sweep.frames.some(frame => frame.timeMs === 92000) },
    { id: "ambient-sweep-joint", value: sweep.joint.phases.length, rule: `the 4 worst joint phases over ${sweep.joint.jointPeriodS}s measured`,
      pass: sweep.joint.phases.length === 4 && sweep.jointMeasured },
    { id: "ambient-sweep-driven", value: sweep.frames.length, rule: "every frame drawn by the page's controller and unchanged through its capture; the light drifts live before and after",
      pass: sweep.driven && sweep.liveBefore.drifting && sweep.liveAfter.drifting },
  ];
}

/**
 * ui-language-spec 2.11.4: the light from the transparent sky must leave the
 * ridge the clear subject. The world-only medians keep their gates; the R3-4
 * silhouette gates also hold on the real page, ambient layer visible, at every
 * ambient phase the sweep measures.
 */
function ambientSilhouetteChecks(sweep: AmbientSilhouetteSweep): NumericAppearanceCheck[] {
  return [
    ...ambientSweepChecks(sweep),
    { id: "ambient-silhouette-delta-l", value: sweep.worst.deltaL, rule: "every frame -14 <= silhouetteDeltaL <= -5",
      pass: sweep.worst.deltaL <= -5 && sweep.worst.lowestDeltaL >= -14 },
    { id: "ambient-silhouette-tiles", value: sweep.worst.tiles, rule: "every frame silhouetteTiles >= 0.50",
      pass: sweep.worst.tiles >= .5 },
  ];
}

/** Test-only terrain clock override; keep every other uniform and animation live. */
async function pinTerrainTime(page: Page, phase: number) {
  await page.addInitScript(value => {
    const names = new WeakMap<WebGLUniformLocation, string>();
    const proto = WebGL2RenderingContext.prototype;
    const locate = proto.getUniformLocation, submit = proto.uniform1f;
    const probe = { calls: 0, applied: [] as number[] };
    (window as Window & { __terrainTimeProbe?: typeof probe }).__terrainTimeProbe = probe;
    proto.getUniformLocation = function(program, name) {
      const location = locate.call(this, program, name);
      if (location) names.set(location, name);
      return location;
    };
    proto.uniform1f = function(location, supplied) {
      if (location && names.get(location) === "uT"
        && this.canvas instanceof HTMLCanvasElement && this.canvas.closest(".world-scene")) {
        probe.calls++;
        if (!probe.applied.includes(value)) probe.applied.push(value);
        return submit.call(this, location, value);
      }
      return submit.call(this, location, supplied);
    };
  }, phase);
}

appearanceTest.describe("terrain breathing highlight safety", () => {
  for (const width of [1280, 1050, 1920]) for (const phase of [9.7, 188, 288, 588]) {
    appearanceTest(`dark horizon ${width} uT=${phase}: breathing retains highlight headroom`, async ({ page }, info) => {
      appearanceTest.setTimeout(90000);
      await page.setViewportSize({ width, height: width === 1920 ? 1080 : 720 });
      await pinTerrainTime(page, phase);
      await installLauncherFixture(page, { theme: "dark", effects: "full", worldScene: "horizon", worldMaterial: "lattice" });
      await page.goto("/");
      await expectWorldAppearance(page, "dark", "horizon");
      const result = await captureAppearanceSeries(page, info.outputPath("terrain-phase"), {
        background: [7, 8, 11], stability: "fixed",
      });
      await expectWorldAppearance(page, "dark", "horizon");
      const probe = await page.evaluate(() => (window as Window & {
        __terrainTimeProbe?: { calls: number; applied: number[] }
      }).__terrainTimeProbe);
      expect(probe?.calls).toBeGreaterThan(0);
      expect(probe?.applied).toEqual([phase]);
      const numeric = result.samples.map(sample => ({ index: sample.index,
        p95: sample.island.p95, islandWhite: sample.island.pureWhiteFraction, lowerWhite: sample.lower.fraction,
        pass: sample.island.p95 !== null && sample.island.p95 <= 200
          && sample.island.pureWhiteFraction !== null && sample.island.pureWhiteFraction < .005
          && sample.lower.fraction !== null && sample.lower.fraction < .001,
      }));
      // Revision 4: judge startup brightness at the same terrain phase in each
      // width. The unfrozen burst retains its other gates and records its mean.
      const startupMean = phase === 9.7 ? { value: result.medians.islandMean,
        rule: "90 <= mean <= 150 at uT=9.7 after settling",
        pass: result.medians.islandMean >= 90 && result.medians.islandMean <= 150 } : null;
      await writeFile(info.outputPath("terrain-breathing.json"), JSON.stringify({
        width, phase, probe, runtime: result.runtime, waiting: result.settlingWait, numeric,
        startupMean, medians: result.medians,
        allNumericPass: numeric.every(row => row.pass) && (startupMean?.pass ?? true),
        diagnostics: result.samples.map(sample => ({ index: sample.index, mean: sample.island.mean, uniforms: sample.uniforms,
          coverage: sample.island.coverage, valid: sample.island.valid })),
        manual: { status: "not-assessed-by-automated-test", checks: phase === 9.7
          ? [{ id: "R2-19-feet-on-island", screenshot: info.outputPath("terrain-phase", "normal-2.png") }] : [] },
      }, null, 2));
      for (const frame of numeric) expect.soft(frame.pass, `phase ${phase}, frame ${frame.index}: ${JSON.stringify(frame)}`).toBe(true);
      if (startupMean) expect.soft(startupMean.pass, `startup brightness: ${JSON.stringify(startupMean)}`).toBe(true);
    });
  }
});

/** Clouds and the weather menu lie over the sky that the light ridge is measured against. */
async function bareSky(page: Page) {
  await page.addStyleTag({ content: ".vx-home-weather { visibility: hidden !important; }" });
}

appearanceTest.describe("review A appearance budgets", () => {
  for (const theme of ["dark", "light"] as const) for (const width of [1280, 1050]) {
    appearanceTest(`${theme} ${width}: home lower-world coverage stays within its visual budget`, async ({ page }, info) => {
      if (theme === "light") appearanceTest.setTimeout(150000);
      await page.setViewportSize({ width, height: 720 });
      await installLauncherFixture(page, { theme, ...(theme === "light" && { worldWeather: "clear" }) });
      await page.goto("/");
      if (theme === "light") await bareSky(page);
      await expectWorldAppearance(page, theme, "horizon");
      const sample = await captureAppearanceSeries(page, info.outputPath("appearance"), {
        background: theme === "dark" ? [7, 8, 11] : [243, 241, 235],
      });
      const ambientSweep = theme === "light" ? await captureAmbientSilhouetteSweep(page, info.outputPath("ambient-silhouette"), {
        background: [243, 241, 235],
      }) : null;
      const baseline = await appearanceBudget(theme, width);
      // Preserve the approved five-point design increment. S1 adds three
      // standard deviations measured from the independent d5e31ad reference.
      const silhouetteChecks = theme === "light"
        ? [...lightHorizonChecks(sample.medians), ...ambientSilhouetteChecks(ambientSweep!)] : [];
      const checks: NumericAppearanceCheck[] = [
        { id: "home-coverage", value: sample.medians.coveragePercent, rule: `coverage <= ${baseline.coverageLimit}`,
          pass: baseline.coverageLimit !== null && sample.medians.coveragePercent <= baseline.coverageLimit },
        ...silhouetteChecks,
      ];
      // Save failed baseline measurements too; assertion failures must not hide
      // the normal-frame silhouette values used to diagnose R3-4.
      await writeFile(info.outputPath("numeric-acceptance.json"), JSON.stringify({
        scenario: { theme, width, height: 720, scene: "horizon" }, numeric: checks,
        allAGatesPass: checks.every(check => check.pass), waiting: sample.settlingWait, medians: sample.medians,
        frames: sample.samples.map(frame => ({ index: frame.index, at: frame.before.at, normalUniforms: frame.normalUniforms,
          coveragePercent: frame.coveragePercent, silhouette: frame.silhouette, lower: frame.lower })),
        ambientSilhouette: ambientSweep && { worst: ambientSweep.worst, orbitWorst: ambientSweep.orbitWorst, jointWorst: ambientSweep.jointWorst,
          orbitSpanMs: ambientSweep.orbitSpanMs, joint: ambientSweep.joint, frames: ambientSweep.frames.length },
      }, null, 2));
      expect(baseline.coverageLimit).not.toBeNull();
      expect(sample.medians.coveragePercent).toBeLessThanOrEqual(baseline.coverageLimit!);
      for (const check of silhouetteChecks)
        expect.soft(check.pass, `${check.id}: ${check.value}; ${check.rule}`).toBe(true);
    });
  }
  appearanceTest("dark 1280: Aurora sees quiet title bands across all content pages", async ({ page }, info) => {
    await page.setViewportSize({ width: 1280, height: 720 });
    await installLauncherFixture(page, { theme: "dark" });
    await page.goto("/"); await page.waitForTimeout(3500);
    await page.locator('.vx-floating-nav [data-page="home"]').click(); await page.waitForTimeout(700);
    // Review A2 budgets the world's point field behind content titles; the R9
    // ambient light layer under the transparent sky is measured without it.
    const { ambient } = await excludeAmbientLight(page);
    const results = [];
    for (const id of ["library", "discover", "multiplayer", "downloads", "accounts", "settings"]) {
      if (id === "downloads" || id === "accounts") await openLayerPage(page, id);
      else await page.locator(`.vx-floating-nav [data-page="${id}"]`).click();
      // Camera springs advance by at most one 30 Hz step per frame. At
      // 700 ms a slow renderer can still be showing the Home ridge.
      await page.waitForFunction(station => {
        const scene = document.querySelector<HTMLElement>(".vx-global-scene");
        return scene?.dataset.worldStation === station && scene.dataset.worldActive === "false";
      }, id);
      const metrics = worldAppearanceMetrics(decodePng(await page.screenshot({ path: info.outputPath(`content-${id}.png`), scale: "css" })), [7, 8, 11]);
      results.push({ page: id, ...metrics });
      expect.soft(metrics.title.fraction, `${id}: title band pixels brighter than 60/255`).toBeLessThan(.005);
    }
    await writeFile(info.outputPath("content-appearance.json"), JSON.stringify({ ambient, results }, null, 2));
  });
});

/**
 * The terrain clock and the ambient clock come apart in use: a running game
 * slows the world to 0.12x while the light pauses and later resumes at the
 * elapsed time, so any terrain phase can meet any light phase. These are the
 * light horizon's least-contrast terrain phases in 7 minutes of live terrain
 * with the ambient layer hidden (normal frames every 2 s): there the world
 * alone keeps silhouetteDeltaL -5.58 (1280) and -5.34 (1050) but its 16px
 * tiles fall to 0.478 and 0.453.
 */
const LEAST_CONTRAST_TERRAIN = [
  { width: 1280, phase: 214 },
  { width: 1050, phase: 314 },
] as const;

appearanceTest.describe("light horizon at its least-contrast terrain phase", () => {
  for (const { width, phase } of LEAST_CONTRAST_TERRAIN) {
    appearanceTest(`light ${width} uT=${phase}: the ridge stays the subject along every light field's whole drift path`, async ({ page }, info) => {
      appearanceTest.setTimeout(150000);
      await page.setViewportSize({ width, height: 720 });
      await pinTerrainTime(page, phase);
      await installLauncherFixture(page, { theme: "light", effects: "full", worldScene: "horizon", worldMaterial: "lattice", worldWeather: "clear" });
      await page.goto("/");
      await bareSky(page);
      await expectWorldAppearance(page, "light", "horizon");
      const world = await captureAppearanceSeries(page, info.outputPath("terrain-phase"), {
        background: [243, 241, 235], stability: "fixed",
      });
      const sweep = await captureAmbientSilhouetteSweep(page, info.outputPath("ambient-silhouette"), {
        background: [243, 241, 235],
      });
      await expectWorldAppearance(page, "light", "horizon");
      const probe = await page.evaluate(() => (window as Window & {
        __terrainTimeProbe?: { calls: number; applied: number[] }
      }).__terrainTimeProbe);
      // The light must not break a gate the world meets on its own at this phase.
      // Gated: every field's whole drift path (the orbit frames). Recorded: the
      // rare joint alignments of all fields, which can coincide with this phase.
      const worldTiles = world.medians.silhouetteTiles, tilesGated = worldTiles >= .5;
      const checks: NumericAppearanceCheck[] = [
        { id: "terrain-phase", value: phase, rule: "every terrain submission used the pinned uT",
          pass: (probe?.calls ?? 0) > 0 && JSON.stringify(probe?.applied) === JSON.stringify([phase]) },
        { id: "world-silhouette-delta-l", value: world.medians.silhouetteDeltaL, rule: "world alone -14 <= silhouetteDeltaL <= -5",
          pass: world.medians.silhouetteDeltaL >= -14 && world.medians.silhouetteDeltaL <= -5 },
        ...ambientSweepChecks(sweep),
        { id: "ambient-silhouette-delta-l", value: sweep.orbitWorst.deltaL, rule: "every orbit frame -14 <= silhouetteDeltaL <= -5",
          pass: sweep.orbitWorst.deltaL <= -5 && sweep.orbitWorst.lowestDeltaL >= -14 },
      ];
      if (tilesGated) checks.push({ id: "ambient-silhouette-tiles", value: sweep.orbitWorst.tiles,
        rule: "every orbit frame silhouetteTiles >= 0.50", pass: sweep.orbitWorst.tiles >= .5 });
      await writeFile(info.outputPath("numeric-acceptance.json"), JSON.stringify({
        scenario: { theme: "light", width, height: 720, scene: "horizon", terrainPhase: phase }, probe, numeric: checks,
        allGatesPass: checks.every(check => check.pass), worldMedians: world.medians,
        recordOnly: [
          ...tilesGated ? [] : [{ id: "ambient-silhouette-tiles", value: sweep.orbitWorst.tiles,
            reason: `the world alone has silhouetteTiles ${worldTiles} < 0.50 at this terrain phase` }],
          { id: "ambient-joint-silhouette", value: sweep.jointWorst,
            reason: "joint alignments of all fields over their joint drift period, met with the world's least-contrast phase" }],
        ambientSilhouette: { worst: sweep.worst, orbitWorst: sweep.orbitWorst, jointWorst: sweep.jointWorst,
          orbitSpanMs: sweep.orbitSpanMs, joint: sweep.joint, frames: sweep.frames.length },
      }, null, 2));
      for (const check of checks) expect.soft(check.pass, `${check.id}: ${check.value}; ${check.rule}`).toBe(true);
    });
  }
});

/** Terrain seconds after which the horizon island has finished assembling (valid-roi coverage >= 0.9 measured). */
const ANCHORED_ISLAND_MIN_TERRAIN_TIME = 5;

appearanceTest.describe("round 2 anchored island acceptance", () => {
  const cases = [
    { theme: "dark", width: 1280, height: 720, scene: "horizon" },
    { theme: "dark", width: 1050, height: 720, scene: "horizon" },
    { theme: "dark", width: 1920, height: 1080, scene: "horizon" },
    { theme: "light", width: 1280, height: 720, scene: "horizon" },
    { theme: "dark", width: 1280, height: 720, scene: "massif" },
    { theme: "light", width: 1280, height: 720, scene: "massif" },
  ] as const;
  for (const { theme, width, height, scene } of cases) {
    const recordOnly = theme === "light" && scene === "massif";
    const criterion = recordOnly ? "record-only silhouette diagnostics" : "anchored island and its surroundings meet their budgets";
    appearanceTest(`M1/M2 ${theme} ${scene} ${width}: ${criterion}`, async ({ page }, info) => {
      const lightHorizon = theme === "light" && scene === "horizon";
      appearanceTest.setTimeout(lightHorizon ? 150000 : 90000);
      await page.setViewportSize({ width, height });
      await installLauncherFixture(page, { theme, effects: "full", worldScene: scene, worldMaterial: "lattice", ...(lightHorizon && { worldWeather: "clear" }) });
      await page.goto("/");
      if (lightHorizon) await bareSky(page);
      await expectWorldAppearance(page, theme, scene);
      // The live island is still assembling in the first seconds of terrain time: its ROI coverage
      // climbs from 0.84 (uT 2) through 0.86 (uT 4) to >=0.9 (uT 9.7), and where the first sample lands
      // depended on wall-clock jitter. Start every horizon series from a fixed terrain time instead (valid-roi stays 85 %).
      if (scene === "horizon") await page.waitForFunction(
        minimum => (window as unknown as { __voxelightWorldUniformProbe?: { read(): { uT: number } } }).__voxelightWorldUniformProbe?.read().uT! >= minimum,
        ANCHORED_ISLAND_MIN_TERRAIN_TIME, { timeout: 30000 });
      const sampled = await captureAppearanceSeries(page, info.outputPath("anchored-island"), {
        background: theme === "dark" ? [7, 8, 11] : [243, 241, 235],
      });
      const ambientSweep = lightHorizon ? await captureAmbientSilhouetteSweep(page, info.outputPath("ambient-silhouette"), {
        background: [243, 241, 235],
      }) : null;
      await expectWorldAppearance(page, theme, scene);
      const measured = sampled.medians;
      const checks: NumericAppearanceCheck[] = [];
      if (scene === "horizon") checks.push(
        { id: "valid-roi", value: Math.min(...sampled.samples.map(sample => sample.island.coverage)),
          rule: "Every sampled ROI covers >=85% non-background pixels before the neutral filter",
          pass: sampled.samples.every(sample => sample.island.valid) },
      );
      if (theme === "dark" && scene === "horizon") {
        checks.push(
          { id: "island-p95", value: measured.islandP95, rule: "p95 <= 200", pass: measured.islandP95 <= 200 },
          { id: "island-white", value: measured.islandWhiteFraction, rule: "pure white <0.005", pass: measured.islandWhiteFraction < .005 },
        );
      }
      if (theme === "dark") checks.push(
        { id: "lower-white", value: measured.lowerWhiteFraction, rule: "normal lower-world white <0.001", pass: measured.lowerWhiteFraction < .001 },
      );
      if (scene === "horizon") {
        const baseline = await appearanceBudget(theme, width);
        if (!baseline.outsideApplies || !baseline.sources["287a3af"]?.complete || baseline.outsideLimit === null)
          throw new Error(`Missing matched historical outside-island references for ${theme}-${width}`);
        checks.push({ id: "outside-island", value: measured.outsideMeanAbsDelta,
          rule: `<= d5e31ad + 0.35*(287a3af-d5e31ad) = ${baseline.outsideLimit}`,
          pass: measured.outsideMeanAbsDelta <= baseline.outsideLimit });
        if (theme === "light") {
          // The owner rejected the muddy grey light island of beta.3 (a4f756e, mean about 157),
          // and the near-white paper of the first Home pass (about 225) dissolved into the page.
          // The island is now a paper model lit from above: visibly darker than the page (243)
          // so its blocks read, and lighter than the old grey.
          checks.push({ id: "light-island-tone", value: measured.islandMean, rule: "175 <= islandMean <= 212",
            pass: measured.islandMean >= 175 && measured.islandMean <= 212 });
        }
      }
      // The user explicitly restricted this gate after inspecting the actual
      // content of the proportional ROI in the other scenes and themes.
      if (theme === "dark" && scene === "horizon" && width === 1280)
        checks.push({ id: "far-p95", value: measured.farP95, rule: "60 <= p95 <= 90", pass: measured.farP95 >= 60 && measured.farP95 <= 90 });
      if (lightHorizon) checks.push(...lightHorizonChecks(measured), ...ambientSilhouetteChecks(ambientSweep!));
      const manualScreenshot = scene === "massif" ? info.outputPath("massif-manual.png") : null;
      if (manualScreenshot) await page.screenshot({ path: manualScreenshot, scale: "css" });
      await writeFile(info.outputPath("numeric-acceptance.json"), JSON.stringify({
        scenario: { theme, width, height, scene }, recordOnly, numeric: checks,
        allAGatesPass: checks.every(check => check.pass),
        waiting: sampled.settlingWait, medians: measured,
        frames: sampled.samples.map(sample => ({ index: sample.index, at: sample.hiddenGeometry.at,
          uniforms: sample.uniforms, normalUniforms: sample.normalUniforms,
          island: sample.island, outside: sample.outside, far: sample.far, lower: sample.lower, silhouette: sample.silhouette })),
        ambientSilhouette: ambientSweep && { worst: ambientSweep.worst, orbitWorst: ambientSweep.orbitWorst, jointWorst: ambientSweep.jointWorst,
          orbitSpanMs: ambientSweep.orbitSpanMs, joint: ambientSweep.joint, frames: ambientSweep.frames.length },
        diagnostics: { farP95: measured.farP95, outsideMeanAbsDelta: measured.outsideMeanAbsDelta,
          silhouette: { scope: theme === "light" && scene === "horizon" ? "see-numeric-checks" : "record-only",
            deltaL: measured.silhouetteDeltaL, tiles: measured.silhouetteTiles, farP05: measured.silhouetteFarP05, skyOffset: measured.skyOffset },
          island: { scope: scene === "massif" ? "record-only" : "see-numeric-checks", meanScope: recordOnly ? "record-only" : theme === "dark" ? "record-only; startup mean gate uses fixed uT=9.7" : "relative baseline gate", coverage: measured.islandCoverage,
            mean: measured.islandMean, p95: measured.islandP95, whiteFraction: measured.islandWhiteFraction } },
        manual: { status: "not-assessed-by-automated-test", checks: manualScreenshot
          ? [{ id: "massif-island-surface", criterion: recordOnly ? "Record whether the light mountain silhouette is too weak; no numeric gate applies" : "Inspect mountain surface for an overall gray or dark cast", screenshot: manualScreenshot }] : [] },
      }, null, 2));
      for (const check of checks)
        expect.soft(check.pass, `${check.id}: ${check.value}; ${check.rule}${check.id === "valid-roi" ? "; ROI 未覆盖岛面" : ""}`).toBe(true);
    });
  }
});

const targets: ContrastTarget[] = [
  { name: "title", selector: ".vx-home__console-name", minimum: 3, nominalDuringIntro: true },
  { name: "metadata", selector: '.vx-home__meta li, .vx-launch-steps li:not([data-state="past"])', minimum: 4.5, nominalDuringIntro: true },
  { name: "operation", selector: ".vx-launch-console__content:not([inert]) .vx-button:not(.vx-button--icon) .vx-button__label", minimum: 4.5, optional: true },
  { name: "preparation", selector: ".vx-launch-console__stage, .vx-launch-console__status-line[data-visibility='visible'] .vx-launch-console__status-text", minimum: 4.5, optional: true },
  { name: "progress value", selector: ".vx-launch-console__progress-text", minimum: 4.5, optional: true },
  { name: "running", selector: ".vx-launch-console__running-label > span:last-child", minimum: 4.5, optional: true },
];

const previewSourceTarget: ContrastTarget = { name: "preview source", selector: ".vx-home__preview-source", minimum: 4.5 };

interface FixtureControl { progress(stage: string, fraction: number): void; completeLaunch(): void }
type ControlledWindow = Window & { __worldAcceptanceFixture?: FixtureControl; __completeFixtureLaunch?: () => void };

/** Control transport completion and emit the same progress event the real controller consumes. */
async function installControlledLaunch(page: Page) {
  await page.addInitScript(() => {
    interface FixtureApi {
      transformCallback(callback: (value: unknown) => void): number;
      invoke(name: string, args?: Record<string, unknown>): Promise<unknown>;
    }
    const host = window as unknown as { __TAURI_INTERNALS__?: FixtureApi };
    const callbacks = new Map<number, (value: unknown) => void>();
    let progressHandler = 0, launchTaskId = "";
    const wrapped = new WeakSet<FixtureApi>();
    function attach(api: FixtureApi) {
      if (wrapped.has(api)) return;
      wrapped.add(api);
      const invoke = api.invoke, transform = api.transformCallback;
      api.transformCallback = callback => { const id = transform(callback); callbacks.set(id, callback); return id; };
      api.invoke = async (name, args) => {
        if (name === "plugin:event|listen" && args?.event === "launcher://progress") progressHandler = Number(args.handler);
        if (name === "launch_game") launchTaskId = String(args?.taskId);
        return invoke(name, args);
      };
    }
    // Playwright does not guarantee ordering across init scripts. Hook either
    // the fixture's existing API or its later assignment before app code runs.
    let api = host.__TAURI_INTERNALS__;
    Object.defineProperty(host, "__TAURI_INTERNALS__", { configurable: true, enumerable: true,
      get: () => api, set(value: FixtureApi) { api = value; attach(value); } });
    if (api) attach(api);
    (window as ControlledWindow).__worldAcceptanceFixture = {
      completeLaunch: () => {
        const finish = (window as ControlledWindow).__completeFixtureLaunch;
        if (!finish) throw new Error("Manual launch completion was not configured");
        finish();
      },
      progress(stage, fraction) {
        const completed = Math.round(fraction * 100);
        const callback = callbacks.get(progressHandler);
        if (!callback) throw new Error("Launcher progress listener has not registered");
        callback({ event: "launcher://progress", id: 1, payload: { taskId: launchTaskId, versionId: "1.21.1", operation: "launch", stage,
          completed, total: 100, bytesCompleted: completed, bytesTotal: 100, message: `Acceptance progress ${completed}%` } });
      },
    };
  });
}

/** The names of the launch steps have glided to their places. */
async function stepNamesSettled(page: Page) {
  await expect(page.locator('.vx-launch-steps li[data-state="active"]')).toHaveCSS("opacity", "1");
  await expect.poll(() => page.locator(".vx-launch-steps ol").evaluate(list => list.getAnimations({ subtree: true }).length)).toBe(0);
}

async function captureState(page: Page, directory: string, state: string, recorded?: WorldContrastReport,
  contrastTargets: ContrastTarget[] = targets): Promise<WorldContrastReport> {
  const scene = page.locator(".vx-global-scene");
  // The entrance lasts only 2.5 real seconds. Capture its current compositor
  // first and validate the batched before/after metadata, without serial IPC
  // preflights consuming that finite observation window.
  if (state !== "intro") {
    await expect(scene.locator(".world-scene__canvas")).toBeVisible();
    await expect(scene).toHaveAttribute("data-world-tier", "animated");
    await expect(scene).toHaveAttribute("data-world-material", "lattice");
    await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(0);
  }
  if (state.startsWith("running")) {
    await expect(page.locator(".vx-overture-root")).toHaveAttribute("data-overture-playing", "false");
    await expect(scene).toHaveAttribute("data-paused", "false");
  }
  const report = recorded ?? await captureTextContrast(page, contrastTargets, resolve(directory, `${state}-under-text.png`));
  await writeFile(resolve(directory, `${state}-contrast.json`), JSON.stringify(report, null, 2));
  for (const frame of [report.before, report.after]) {
    expect(frame.tier).toBe("animated"); expect(frame.material).toBe("lattice");
    expect(Number(frame.frames)).toBeGreaterThan(0);
  }
  expect(report.scrim, "The local scrim must remain painted during sampling").not.toBe("none");
  for (const region of report.regions) {
    expect(region.sampledPixels, `${state}: ${region.name} has real compositor pixels`).toBeGreaterThan(0);
    if (!region.nominalOnly) {
      expect(region.paintVisible, `${state}: ${region.name} must actually be visible`).toBe(true);
      expect(region.paintOpacity, `${state}: ${region.name} must actually be visible`).toBeGreaterThanOrEqual(.999);
    }
    expect(region.contrast, `${state}: ${region.name} '${region.text}' at (${region.worstPixel.x},${region.worstPixel.y}), background ${region.worstPixel.rgb}`)
      .toBeGreaterThanOrEqual(region.minimum);
  }
  return report;
}

function expectIntroFrame(report: WorldContrastReport, theme: "dark" | "light") {
  expect(report.before).toMatchObject({ intro: "on", stage: "console", theme });
  expect(report.after).toMatchObject({ intro: "off", theme });
  const frame = report.frameEvidence!;
  expect(frame.source).toBe("CDP Page.screencastFrame");
  expect(frame.domBefore).toMatchObject({ intro: "on", stage: "console", theme });
  expect(["console", "trailing"]).toContain(frame.bracket);
  expect(frame.domAfter).toMatchObject(frame.bracket === "console"
    ? { intro: "on", stage: "console", theme }
    : { intro: "off", theme });
  if (frame.bracket === "trailing") expect((frame.domAfter as WorldContrastReport["after"]).stage).toBeUndefined();
  expect(Number(frame.timestampEpochMs)).toBeGreaterThanOrEqual(Number(frame.beforeEpochMs));
  expect(Number(frame.timestampEpochMs)).toBeLessThanOrEqual(Number(frame.afterEpochMs));
  // A console bracket lies inside the intro; a trailing bracket may close just after the
  // flag turns off, bounded by the trailing observation above (same painted console).
  if (frame.bracket === "console") expect(Number(frame.timestampEpochMs)).toBeLessThan(Number(frame.offEpochMs));
  expect(Number(frame.candidateFrames)).toBeGreaterThan(0);
}

appearanceTest.describe("review E1 mandatory preview source", () => {
  appearanceTest.afterEach(async ({ page }, info) => {
    const runtime = await page.evaluate(() => {
      const gl = document.querySelector<HTMLCanvasElement>(".world-scene__canvas")?.getContext("webgl2");
      const extension = gl?.getExtension("WEBGL_debug_renderer_info");
      return { renderer: extension ? String(gl!.getParameter(extension.UNMASKED_RENDERER_WEBGL)) : null,
        dpr: devicePixelRatio, viewport: { width: innerWidth, height: innerHeight },
        world: { ...(document.querySelector<HTMLElement>(".world-scene")?.dataset ?? {}) } };
    });
    await writeFile(info.outputPath("browser-runtime.json"), JSON.stringify(runtime, null, 2));
    expect(runtime.renderer).toBeTruthy();
    expect(runtime.renderer).not.toMatch(/swiftshader|llvmpipe|softpipe|software|basic render/i);
    expect(runtime.dpr).toBe(1);
  });

  for (const theme of ["dark", "light"] as const) for (const width of [1280, 1050]) {
    appearanceTest(`${theme} ${width}x720: no-account home contrast holds through intro and idle`, async ({ page }) => {
      const directory = resolve(evidence, `no-account-${theme}-${width}x720`);
      await mkdir(directory, { recursive: true });
      const errors: string[] = [];
      page.on("pageerror", error => errors.push(error.message));
      page.on("console", message => { if (message.type() === "error") errors.push(message.text()); });
      await page.setViewportSize({ width, height: 720 });
      await page.emulateMedia({ reducedMotion: "no-preference", contrast: "no-preference" });
      await installLauncherFixture(page, { noAccount: true, theme, effects: "full", worldScene: "horizon", worldMaterial: "lattice" });
      // The default character has no visible caption, only the panel's name.
      const noAccountTargets = [...targets];
      const intro = await captureState(page, directory, "intro",
        await captureIntroOnLoad(page, noAccountTargets, resolve(directory, "intro-under-text.png")), noAccountTargets);
      expectIntroFrame(intro, theme);
      await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
      expect(intro.after.intro).toBe("off");
      expect(intro.after.stage).toBeUndefined();
      await expect(page.locator(".vx-home__identity")).toHaveCSS("opacity", "1");
      await expect(page.locator(previewSourceTarget.selector)).toHaveCount(0);
      await expect(page.locator(".vx-home__character-panel")).toHaveAttribute("aria-label", "默认角色预览");
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      // Without an account the real controller rejects launch before preparing;
      // these cases cover the preview's reachable intro and idle states only.
      const idle = await captureState(page, directory, "idle", undefined, noAccountTargets);
      for (const report of [intro, idle]) {
        expect(report.before.theme).toBe(theme);
        expect(report.after.theme).toBe(theme);
      }
      await page.screenshot({ path: resolve(directory, "idle-visible.png"), scale: "css" });
      await writeFile(resolve(directory, "states.json"), JSON.stringify({ intro, idle }, null, 2));
      expect(errors).toEqual([]);
    });
  }
});

for (const theme of ["dark", "light"] as const) for (const [width, height] of [[1050, 720], [1440, 1000]]) {
  // As in the no-account contrast test, use the native compositor. Software
  // rendering can skip the entire fully painted part of the console entrance.
  appearanceTest(`${theme} ${width}x${height}: composited home text contrast holds through intro, idle, front and running`, async ({ page }) => {
    appearanceTest.setTimeout(120_000);
    const directory = resolve(evidence, `${theme}-${width}x${height}`); await mkdir(directory, { recursive: true });
    const errors: string[] = [];
    page.on("pageerror", error => errors.push(error.message));
    page.on("console", message => { if (message.type() === "error") errors.push(message.text()); });
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ reducedMotion: "no-preference", contrast: "no-preference" });
    await installLauncherFixture(page, { theme, effects: "full", worldScene: "horizon", worldMaterial: "lattice", manualLaunchCompletion: true });
    await installControlledLaunch(page);
    const intro = await captureState(page, directory, "intro",
      await captureIntroOnLoad(page, targets, resolve(directory, "intro-under-text.png")));
    expectIntroFrame(intro, theme);
    await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 3500 });
    await expect(page.locator(".vx-home__identity")).toHaveCSS("opacity", "1");
    await expect(page.locator(previewSourceTarget.selector)).toHaveCount(0);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const reports: Record<string, WorldContrastReport> = { intro };
    reports.idle = await captureState(page, directory, "idle");
    await page.screenshot({ path: resolve(directory, "idle-visible.png"), scale: "css" });

    const scene = page.locator(".vx-global-scene");
    await page.getByRole("button", { name: "启动游戏", exact: true }).click();
    await expect(scene).toHaveAttribute("data-world-phase", "preparing");
    await expect(page.getByText("27%", { exact: true })).toBeVisible();
    await stepNamesSettled(page);
    await expect(page.locator(".vx-launch-console__content[data-launch-content='preparing']")).toHaveCSS("opacity", "1");
    await expect(page.locator(".vx-launch-console__status-line[data-visibility='visible']")).toHaveCSS("opacity", "1");
    await expect.poll(async () => {
      const front = Number(await scene.getAttribute("data-world-front"));
      const frontMax = Number(await scene.getAttribute("data-world-front-max"));
      return frontMax > 0 && front > 0 && front < frontMax;
    }, { timeout: 30_000 }).toBe(true);
    reports["front-27"] = await captureState(page, directory, "front-27");
    let previousFront = Number(reports["front-27"].before.front);
    // Keep the two later contrast samples at 70% and 95% of the whole route.
    for (const [stage, local, percent, minRatio] of [["natives", .5, "70%", .7], ["account-check", .75, "95%", .9]] as const) {
      await page.evaluate(({ stage, local }) => (window as ControlledWindow).__worldAcceptanceFixture!.progress(stage, local), { stage, local });
      await expect(page.getByText(percent, { exact: true })).toBeVisible();
      await stepNamesSettled(page);
      await expect(page.locator('[data-launch-stage-layer="in"]')).toHaveCSS("opacity", "1");
      await expect.poll(async () => {
        const front = Number(await scene.getAttribute("data-world-front"));
        const frontMax = Number(await scene.getAttribute("data-world-front-max"));
        return frontMax > 0 && front >= frontMax * minRatio && front >= previousFront;
      }, { timeout: 30_000 }).toBe(true);
      const state = `front-${Number.parseInt(percent, 10)}`;
      reports[state] = await captureState(page, directory, state);
      expect(reports[state].before.phase).toBe("preparing");
      previousFront = Number(reports[state].before.front);
    }
    await page.evaluate(() => (window as ControlledWindow).__worldAcceptanceFixture!.completeLaunch());
    await expect(scene).toHaveAttribute("data-world-phase", "running");
    await expect(page.locator(".vx-launch-console__content[data-launch-content='running']")).toHaveCSS("opacity", "1");
    await expect(page.locator(".vx-launch-console__status-line[data-visibility='visible']")).toHaveCSS("opacity", "1");
    await expect.poll(async () => {
      const front = Number(await scene.getAttribute("data-world-front"));
      const frontMax = Number(await scene.getAttribute("data-world-front-max"));
      return frontMax > 0 && front === frontMax;
    }).toBe(true);
    reports["running-front"] = await captureState(page, directory, "running-front");
    await expect.poll(async () => await scene.getAttribute("data-world-settled"), { timeout: 15_000 }).toBe("true");
    await expect.poll(async () => {
      const before = Number(await scene.getAttribute("data-world-frames"));
      await page.waitForTimeout(700);
      return Number(await scene.getAttribute("data-world-frames")) - before;
    }, { timeout: 15_000 }).toBeGreaterThan(0);
    reports["running-settled"] = await captureState(page, directory, "running-settled");
    await expect(page.locator(previewSourceTarget.selector)).toHaveCount(0);
    for (const report of Object.values(reports)) {
      expect(report.before.theme).toBe(theme); expect(report.after.theme).toBe(theme);
    }
    await page.screenshot({ path: resolve(directory, "running-visible.png"), scale: "css" });
    await writeFile(resolve(directory, "states.json"), JSON.stringify(reports, null, 2));
    expect(errors).toEqual([]);
  });
}

async function openAppearance(page: Page) {
  await page.locator('button[data-page="settings"]').click();
  await page.locator(".vx-settings-nav").getByRole("button", { name: "外观", exact: true }).click();
  await expect(page.getByRole("combobox", { name: "世界材质", exact: true })).toBeVisible();
}

async function settledHomeResources(page: Page): Promise<WorldResourceSnapshot> {
  await expect(page.locator(".vx-home__character")).toHaveAttribute("data-character-state", "ready");
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  let previous = "", matches = 0, latest: WorldResourceSnapshot;
  await expect.poll(async () => {
    latest = await snapshotWorldResources(page);
    const key = JSON.stringify({ live: Object.fromEntries(Object.entries(latest.live).filter(([kind]) => kind !== "query")),
      listeners: latest.persistentListeners });
    matches = key === previous ? matches + 1 : 0; previous = key;
    return matches;
  }, { intervals: [100, 200, 300], timeout: 5000 }).toBeGreaterThanOrEqual(2);
  return latest!;
}

test("30 page cycles and 10 scene/material changes retain one context without GPU resource growth", async ({ page }) => {
  test.setTimeout(180_000);
  const directory = resolve(evidence, "resources"); await mkdir(directory, { recursive: true });
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", message => { if (message.type() === "error") errors.push(message.text()); });
  await page.setViewportSize({ width: 1280, height: 720 });
  await page.emulateMedia({ reducedMotion: "no-preference", contrast: "no-preference" });
  await installLauncherFixture(page, { theme: "dark", effects: "full", worldMaterial: "lattice" });
  await installWorldResourceProbe(page);
  await page.goto("/");
  const scene = page.locator(".vx-global-scene"), canvas = scene.locator(".world-scene__canvas");
  await expect(scene).toHaveAttribute("data-world-material", "lattice");
  await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(1);
  const originalCanvas = await canvas.elementHandle();
  // Warm the real content/home lifecycle before comparing a like-for-like state.
  await page.locator('button[data-page="library"]').click(); await expect(page.locator(".vx-library-page")).toBeVisible();
  await page.locator('button[data-page="home"]').click(); await expect(page.locator(".vx-home")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off");
  await page.waitForTimeout(1050);
  // Motion's document projection installs one shared resize listener on its
  // first popup. Include that genuine one-time setup in the home baseline.
  await page.locator(".vx-home__character-panel").hover();
  await expectAnimationSelectorShown(page);
  const picker = page.locator("[data-home-picker]");
  await picker.click();
  await expect(page.locator(".vx-anchored-popup:popover-open")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(page.locator(".vx-anchored-popup:popover-open")).toHaveCount(0);
  await page.mouse.move(20, 110);
  const baseline = await settledHomeResources(page), snapshots: WorldResourceSnapshot[] = [baseline];
  expect(baseline.worldContexts).toBe(1); expect(baseline.contextId).not.toBeNull();
  expect(baseline.worldCanvasCount).toBe(1); expect(baseline.live.texture).toBeGreaterThan(0);
  const firstFrame = Number(await scene.getAttribute("data-world-frames"));
  for (let index = 0; index < 30; index++) {
    await page.locator('button[data-page="library"]').click(); await expect(page.locator(".vx-library-page")).toBeVisible();
    await page.locator('button[data-page="home"]').click(); await expect(page.locator(".vx-home")).toBeVisible();
    if ((index + 1) % 10 === 0) snapshots.push(await snapshotWorldResources(page));
  }
  await openAppearance(page);
  for (let index = 0; index < 10; index++) {
    const material = index % 2 === 0 ? "solid" : "lattice", setting = index % 2 === 0 ? "massif" : "horizon";
    await selectValue(page, "世界场景", setting); await selectValue(page, "世界材质", material);
    await expect(scene).toHaveAttribute("data-world-material", material, { timeout: 15_000 });
    snapshots.push(await snapshotWorldResources(page));
  }
  await page.locator('button[data-page="home"]').click(); await expect(page.locator(".vx-home")).toBeVisible();
  await expect(scene).toHaveAttribute("data-world-material", "lattice");
  await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(firstFrame);
  const returnedFrame = Number(await scene.getAttribute("data-world-frames"));
  await expect.poll(async () => Number(await scene.getAttribute("data-world-frames"))).toBeGreaterThan(returnedFrame);
  const final = await settledHomeResources(page); snapshots.push(final);
  await writeFile(resolve(directory, "gpu-resources.json"), JSON.stringify({ baseline, final, snapshots, errors }, null, 2));
  expect(await canvas.evaluate((node, previous) => node === previous, originalCanvas)).toBe(true);
  for (const snapshot of snapshots) {
    expect(snapshot.worldCanvasCount).toBe(1); expect(snapshot.worldContexts).toBe(1); expect(snapshot.contextId).toBe(baseline.contextId);
    expect(snapshot.duplicateDeletes).toBe(0); expect(snapshot.glErrors).toEqual([]); expect(snapshot.live.query).toBeLessThanOrEqual(4);
  }
  for (const kind of Object.keys(baseline.live).filter(kind => kind !== "query"))
    expect(final.live[kind], `${kind}: live allocation count must return to the lattice baseline`).toBe(baseline.live[kind]);
  // Compare the same home state by target, event type and capture mode. This is
  // the declared persistent-listener scope; once/signal registrations are reported
  // separately rather than being misrepresented as lifecycle-complete coverage.
  expect(final.listenerScope).toBe(baseline.listenerScope);
  for (const key of new Set([...Object.keys(baseline.persistentListeners), ...Object.keys(final.persistentListeners)]))
    expect(final.persistentListeners[key] ?? 0, `${key}: persistent listeners must return to the home baseline`)
      .toBe(baseline.persistentListeners[key] ?? 0);
  expect(errors).toEqual([]);
});

interface WordmarkSample {
  at: number;
  intro: string;
  stage: string | null;
  mode: string | null;
  phase: string | null;
  lit: number;
  visible: number;
  landed: number;
  front: number | null;
  time: number;
  cells: number;
  tone: string | null;
  fallAt: number;
  holdMs: number;
  startup: string | null;
  startupRenderer: string | null;
  startupCharacter: string | null;
  startupDock: string | null;
  startupBeforeFall: string | null;
  startupWarm: string | null;
  worldFallAt: number;
}

interface CalmWordmarkSample {
  at: number;
  mode: string | null;
  phase: string | null;
  lit: number;
  visible: number;
  tone: string | null;
  intro: string;
  tier: string | null;
}

appearanceTest.describe("L-21 terrain uprising wordmark", () => {
  for (const theme of ["dark", "light"] as const) {
    for (const [width, height] of [[1440, 930], [1050, 720]] as const) {
      appearanceTest(`${theme} ${width}x${height}: Aurora sees the Doto wordmark rise from the terrain, hold and fall into the world`, async ({ page }) => {
        appearanceTest.setTimeout(90_000);
        const directory = resolve(evidence, `l21-wordmark-${theme}-${width}x${height}`);
        await mkdir(directory, { recursive: true });
        await page.setViewportSize({ width, height });
        // The machine theme matches the fixture theme, so the boot-time fallback
        // and the stored resolved theme agree on the first painted frame.
        await page.emulateMedia({ reducedMotion: "no-preference", contrast: "no-preference", colorScheme: theme });
        await installLauncherFixture(page, { theme, effects: "full", worldScene: "horizon", worldMaterial: "lattice" });
        await page.addInitScript(() => {
          type Sample = {
            at: number; intro: string; stage: string | null; mode: string | null; phase: string | null;
            lit: number; visible: number; landed: number; front: number | null; time: number; cells: number;
            tone: string | null; fallAt: number; holdMs: number; startup: string | null;
            startupRenderer: string | null; startupCharacter: string | null; startupDock: string | null;
            startupBeforeFall: string | null; startupWarm: string | null; worldFallAt: number;
          };
          const host = window as unknown as { __wordmarkSamples?: Sample[]; __wordmarkDoneAt?: number; __launchReadyAt?: number };
          const samples: Sample[] = [];
          host.__wordmarkSamples = samples;
          const started = performance.now();
          const read = (value: string | undefined) => value === undefined || value === "" ? null : Number(value);
          let stopped = false;
          let sawIntroOn = false;
          let recordedIntroOff = false;
          const tick = () => {
            if (stopped) return;
            const scene = document.querySelector<HTMLElement>(".vx-global-scene");
            const html = document.documentElement;
            if (scene) {
              const mode = scene.dataset.worldWordmarkMode ?? null;
              const intro = html.dataset.worldIntro ?? "off";
              if (intro === "on") sawIntroOn = true;
              // The dock becomes usable during the console stage. The camera
              // and the last falling cells can still be finishing behind it.
              if (html.dataset.worldIntroStage === "console" && host.__launchReadyAt === undefined) {
                const button = document.querySelector<HTMLButtonElement>('[data-launch-action="idle"]');
                const dock = button?.closest(".vx-home__dock-wrap");
                if (button && dock && !button.disabled && !button.closest('[inert], [aria-disabled="true"]')
                  && getComputedStyle(dock).opacity === "1") {
                  const box = button.getBoundingClientRect();
                  const target = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
                  if (button.contains(target)) host.__launchReadyAt = performance.now();
                }
              }
              // The nominal timeline closes the launch flag after WORDMARK_FADE_END_MS
              // without a tail: disposeWordmark() turns the painter off in the same
              // frame, so record one terminal sample regardless of the wordmark mode.
              const terminalOff = intro === "off" && sawIntroOn && !recordedIntroOff;
              if (mode === "cold" || mode === "replay" || intro === "on" || terminalOff) {
                if (terminalOff) recordedIntroOff = true;
                samples.push({
                  at: performance.now(), intro, stage: html.dataset.worldIntroStage ?? null,
                  mode, phase: scene.dataset.worldWordmarkPhase ?? null,
                  lit: read(scene.dataset.worldWordmarkLit) ?? -1, visible: read(scene.dataset.worldWordmarkVisible) ?? -1,
                  landed: read(scene.dataset.worldWordmarkLanded) ?? -1, front: read(scene.dataset.worldWordmarkFront),
                  time: read(scene.dataset.worldWordmarkTime) ?? -1, cells: read(scene.dataset.worldWordmarkCells) ?? -1,
                  tone: scene.dataset.worldWordmarkTone ?? null,
                  fallAt: read(scene.dataset.worldWordmarkFallAt) ?? -1, holdMs: read(scene.dataset.worldWordmarkHoldMs) ?? -1,
                  startup: scene.dataset.worldStartup ?? null,
                  startupRenderer: scene.dataset.worldStartupRenderer ?? null,
                  startupCharacter: scene.dataset.worldStartupCharacter ?? null,
                  startupDock: scene.dataset.worldStartupDock ?? null,
                  startupBeforeFall: scene.dataset.worldStartupBeforeFall ?? null,
                  startupWarm: scene.dataset.worldStartupWarm ?? null,
                  worldFallAt: read(scene.dataset.worldFallAt) ?? -1,
                });
              }
              // The launch flag closes while the last cells may still be in
              // their tail; keep sampling until the painter itself is off so
              // the landing assertion sees the whole shot.
              if (html.dataset.worldIntro === "off" && scene.dataset.worldWordmark !== "on" && sawIntroOn) {
                stopped = true;
                host.__wordmarkDoneAt = performance.now();
                return;
              }
            }
            if (performance.now() - started < 6000) requestAnimationFrame(tick);
          };
          requestAnimationFrame(tick);
        });

        const cdp = await page.context().newCDPSession(page);
        const frames: { timestamp: number; data: string }[] = [];
        const acknowledgements: Promise<unknown>[] = [];
        let failures: string[] = [];
        const onFrame = (frame: { data: string; sessionId: number; metadata?: { timestamp?: number } }) => {
          const timestamp = frame.metadata?.timestamp;
          if (timestamp !== undefined && Number.isFinite(timestamp)) frames.push({ timestamp, data: frame.data });
          acknowledgements.push(cdp.send("Page.screencastFrameAck", { sessionId: frame.sessionId }).catch(error => failures.push(String(error))));
        };
        try {
          cdp.on("Page.screencastFrame", onFrame);
          await cdp.send("Page.startScreencast", { format: "png", everyNthFrame: 1 });
          await page.goto("/", { waitUntil: "commit" });
          await expect(page.locator("html")).toHaveAttribute("data-world-intro", "off", { timeout: 8000 });
          await page.waitForFunction(() => (window as unknown as { __wordmarkDoneAt?: number }).__wordmarkDoneAt !== undefined, null, { timeout: 3000 });
          await page.waitForTimeout(120);
        } finally {
          await cdp.send("Page.stopScreencast").catch(() => {});
          cdp.off("Page.screencastFrame", onFrame);
          await Promise.allSettled(acknowledgements);
          await cdp.detach().catch(() => {});
        }

        const samples = await page.evaluate(() => (window as unknown as { __wordmarkSamples?: WordmarkSample[] }).__wordmarkSamples ?? []);
        const timing = await page.evaluate(() => {
          const samples = (window as unknown as { __wordmarkSamples?: WordmarkSample[] }).__wordmarkSamples ?? [];
          const on = samples.filter(sample => sample.intro === "on");
          const readyAt = (window as unknown as { __launchReadyAt?: number }).__launchReadyAt;
          return { origin: performance.timeOrigin, firstOnAt: on[0]?.at ?? null, lastOnAt: on.at(-1)?.at ?? null, readyAt };
        });
        const active = samples.filter(sample => sample.intro === "on" && (sample.mode === "cold" || sample.mode === "replay"));
        // The wordmark may finish its landing in the tail after the launch flag
        // has already closed; that tail is still part of the one shot.
        const wholeShot = samples.filter(sample => sample.mode === "cold" || sample.mode === "replay");
        expect(active.length, "the intro is sampled on real animation frames").toBeGreaterThan(25);
        const cells = Math.max(...active.map(sample => sample.cells));
        expect(cells, "the wordmark is built from Doto's 125 lit VOXELIGHT cells").toBe(125);
        // The seeds fade in with the dim world over the first frames; after that
        // no frame of the shot is blank until the landed dots cool away.
        expect(active.filter(sample => sample.time > 16 && sample.time < 1500).every(sample => sample.visible > 0), "no wordmark frame is blank").toBe(true);
        expect(Math.max(...active.map(sample => sample.lit))).toBe(cells);
        const full = active.find(sample => sample.lit === cells);
        expect(full, "the fully lit wordmark is observable").toBeTruthy();
        expect(active[0].fallAt - full!.time, "the fully lit wordmark holds at least 400 ms")
          .toBeGreaterThanOrEqual(400 - 17);
        expect(active[0].holdMs).toBeGreaterThanOrEqual(400);
        expect(wholeShot.some(sample => sample.landed === cells), "every lit cell lands in the shot").toBe(true);
        const fronts = active.map(sample => sample.front).filter((front): front is number => front !== null && Number.isFinite(front));
        expect(fronts.length).toBeGreaterThan(5);
        for (let index = 1; index < fronts.length; index++) expect(fronts[index]).toBeGreaterThanOrEqual(fronts[index - 1] - .01);
        expect(fronts.at(-1)!).toBeGreaterThan(fronts[0]);
        expect([...new Set(wholeShot.map(sample => sample.phase))]).toEqual(expect.arrayContaining(["gather", "hold", "fall"]));
        // The fall must already follow a fully warmed renderer, character
        // canvas/skin and dock; otherwise the first fall frame pays for their
        // first paint and the viewer sees a cut.
        const fall = wholeShot.find(sample => sample.phase === "fall");
        expect(fall, "the fall is observed").toBeTruthy();
        expect(fall!.startup, "start-up work finished before fall").toBe("ready");
        expect(fall!.startupBeforeFall).toBe("true");
        expect(fall!.startupRenderer).toBe("ready");
        expect(fall!.startupCharacter).toBe("ready");
        expect(fall!.startupDock).toBe("ready");
        expect(active.some(sample => sample.phase === "hold" && sample.startupWarm === "on"),
          "the Home first frame is painted under the still-lit wordmark").toBe(true);
        expect(fall!.worldFallAt, "the world-rise trigger shares the fall frame").toBeGreaterThanOrEqual(0);
        const firstOn = samples.find(sample => sample.intro === "on");
        const off = samples.find(sample => sample.intro === "off" && sample.at >= (firstOn?.at ?? 0));
        expect(off, "the intro reaches off").toBeTruthy();
        expect(timing.readyAt, "Launch is ready before the intro closes").toBeDefined();
        expect(timing.readyAt! - active[0].at, "launch-ready stays inside today's budget").toBeLessThanOrEqual(2250);
        expect(timing.readyAt!).toBeLessThanOrEqual(off!.at);
        expect(active.at(-1)!.time).toBeLessThanOrEqual(2100);

        expect(failures).toEqual([]);
        const composited = frames.filter(frame => timing.firstOnAt !== null &&
          frame.timestamp * 1000 >= timing.origin + timing.firstOnAt - 100 &&
          (timing.lastOnAt === null || frame.timestamp * 1000 <= timing.origin + timing.lastOnAt + 100));
        expect(composited.length, "CDP delivered real compositor frames").toBeGreaterThan(25);
        const step = Math.max(1, Math.floor(composited.length / 12));
        const picks = composited.filter((_frame, index) => index % step === 0).slice(0, 12);
        for (const [index, frame] of picks.entries()) {
          const relative = Math.round(frame.timestamp * 1000 - (timing.origin + (timing.firstOnAt ?? 0)));
          await writeFile(resolve(directory, `frame-${String(index).padStart(2, "0")}-${relative}ms.png`), Buffer.from(frame.data, "base64"));
        }
        await writeFile(resolve(directory, "frames.json"), JSON.stringify({
          theme, viewport: { width, height }, mode: "cold", onAt: timing.origin + (timing.firstOnAt ?? 0),
          frames: composited.map(frame => Math.round(frame.timestamp * 1000 - (timing.origin + (timing.firstOnAt ?? 0)))),
          savedFrames: picks.length, launchReadyMs: timing.readyAt! - active[0].at, samples,
        }, null, 2));
      });
    }
  }

  const calmCases = [
    { label: "Lite", effects: "lite" as const, media: { reducedMotion: "no-preference" as const, contrast: "no-preference" as const }, tone: "lit" },
    { label: "reduced motion", effects: "full" as const, media: { reducedMotion: "reduce" as const, contrast: "no-preference" as const }, tone: "lit" },
    { label: "high contrast", effects: "full" as const, media: { reducedMotion: "no-preference" as const, contrast: "more" as const }, tone: "text" },
  ];
  for (const variant of calmCases) {
    appearanceTest(`${variant.label}: a static lit Doto wordmark fades into the world`, async ({ page }) => {
      appearanceTest.setTimeout(60_000);
      const directory = resolve(evidence, `l21-wordmark-${variant.label.replace(/\s+/g, "-")}`);
      await mkdir(directory, { recursive: true });
      await page.setViewportSize({ width: 1440, height: 930 });
      await page.emulateMedia(variant.media);
      await installLauncherFixture(page, { theme: "dark", effects: variant.effects, worldScene: "horizon", worldMaterial: "lattice" });
      await page.addInitScript(() => {
        type Sample = {
          at: number; mode: string | null; phase: string | null; lit: number; visible: number;
          tone: string | null; intro: string; tier: string | null;
        };
        const samples: Sample[] = [];
        (window as unknown as { __calmWordmarkSamples?: Sample[] }).__calmWordmarkSamples = samples;
        const started = performance.now();
        const tick = () => {
          const scene = document.querySelector<HTMLElement>(".vx-global-scene");
          if (scene) {
            const number = (value: string | undefined) => value === undefined || value === "" ? -1 : Number(value);
            samples.push({
              at: performance.now(), mode: scene.dataset.worldWordmarkMode ?? null,
              phase: scene.dataset.worldWordmarkPhase ?? null,
              lit: number(scene.dataset.worldWordmarkLit), visible: number(scene.dataset.worldWordmarkVisible),
              tone: scene.dataset.worldWordmarkTone ?? null,
              intro: document.documentElement.dataset.worldIntro ?? "off",
              tier: scene.dataset.worldTier ?? null,
            });
          }
          if (performance.now() - started < 3500) requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
      });
      await page.goto("/", { waitUntil: "commit" });
      await page.waitForFunction(() => (window as unknown as { __calmWordmarkSamples?: CalmWordmarkSample[] }).__calmWordmarkSamples
        ?.some(sample => sample.mode === "static" && sample.lit === 125), null, { timeout: 5000 });
      await page.screenshot({ path: resolve(directory, "static-wordmark.png"), scale: "css" });
      await expect(page.locator("[data-launch-primary]")).toBeVisible();
      await page.waitForTimeout(1600);
      const samples = await page.evaluate(() => (window as unknown as { __calmWordmarkSamples?: CalmWordmarkSample[] }).__calmWordmarkSamples ?? []);
      const staticSamples = samples.filter(sample => sample.mode === "static");
      const litSamples = staticSamples.filter(sample => sample.phase === "static" || sample.phase === "leaving");
      expect(litSamples.length, "the static wordmark is sampled").toBeGreaterThan(5);
      expect(litSamples.every(sample => sample.lit === 125 && sample.visible === 125), "the static wordmark is fully lit").toBe(true);
      expect(litSamples.every(sample => sample.tone === variant.tone), `tone is ${variant.tone}`).toBe(true);
      expect(staticSamples.some(sample => sample.phase === "done"), "the static wordmark fades away").toBe(true);
      expect(samples.some(sample => sample.mode === "cold"), "calm tiers never run the swept wordmark").toBe(false);
      expect(samples.every(sample => sample.intro === "off"), "the calm wordmark never blocks the Home console").toBe(true);
      await expect(page.locator(".vx-wordmark-fallback")).toHaveCount(0);
      await expect(page.locator(".world-scene__wordmark")).toHaveCount(0);
      if (variant.label === "Lite") await expect(page.locator(".vx-global-scene")).toHaveAttribute("data-world-tier", "css");
      else await expect(page.locator(".vx-global-scene")).toHaveAttribute("data-world-tier", "static");
      await writeFile(resolve(directory, "samples.json"), JSON.stringify({ variant: variant.label, samples }, null, 2));
    });
  }
});
