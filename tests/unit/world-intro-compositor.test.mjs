// SPDX-License-Identifier: GPL-3.0-only
import assert from "node:assert/strict";
import test from "node:test";
import { bracketIntroFrames, introWindowMissed, isFullyPainted } from "../e2e/helpers/world-contrast-probe.ts";

function region(overrides = {}) {
  return { name: "title", text: "Synthetic world", selector: ".vx-home__console-name", minimum: 4.5,
    foreground: [0, 0, 0, 1], paintOpacity: 1, paintVisible: true, nominalOnly: false,
    elementIndex: 0, elementBounds: { x: 0, y: 0, width: 100, height: 20 },
    bounds: [{ x: 0, y: 0, width: 100, height: 20 }], ...overrides };
}

function observation(epochMs, { intro = "on", stage = "console", regions = [region()], scrim = "scrim" } = {}) {
  return { regions, before: { theme: "light", intro, stage, phase: "idle", front: "0", frames: "1",
    tier: "animated", material: "lattice", now: 0, epochMs }, scrim,
    viewport: { width: 1050, height: 720 }, epochMs };
}

const frame = timestampEpochMs => ({ timestampEpochMs, id: `frame-${timestampEpochMs}` });

const revealed = (epochMs, overrides = {}) => observation(epochMs, { intro: "off", stage: undefined, ...overrides });

test("a frame between two fully painted console observations belongs to the intro", () => {
  const candidates = bracketIntroFrames([frame(1050)], [observation(1000), observation(1100)], undefined, 1200);
  assert.equal(candidates.length, 1);
  assert.equal(candidates[0].kind, "console");
  assert.equal(candidates[0].frame.id, "frame-1050");
});

test("the fully revealed state can close the bracket for a frame before the end of the intro", () => {
  const candidates = bracketIntroFrames([frame(1060)], [observation(1000)], revealed(1080), 1070);
  assert.equal(candidates.length, 1);
  assert.equal(candidates[0].kind, "trailing");
});

test("an idle frame cannot stand in for a fully painted console-stage frame", () => {
  const candidates = bracketIntroFrames([frame(1050)], [], revealed(1100), 1000);
  assert.equal(candidates.length, 0);
});

test("faded, invisible, and nominal-only text cannot bracket a frame", () => {
  for (const paint of [{ paintOpacity: .6 }, { paintVisible: false }, { nominalOnly: true }]) {
    const unpainted = observation(1040, { regions: [region(paint)] });
    assert.equal(isFullyPainted(unpainted), false);
    const candidates = bracketIntroFrames([frame(1050)],
      [observation(1000), unpainted, observation(1100)], undefined, 1200);
    assert.equal(candidates.length, 0);
  }
});

test("a frame after intro off is bracketed only up to the trailing observation", () => {
  // The console is fully painted when the flag turns off, so a frame between the
  // flag and the trailing observation still shows it; later frames do not count.
  const candidates = bracketIntroFrames([frame(1070), frame(1071), frame(1101)], [observation(1000)], revealed(1100), 1070);
  assert.deepEqual(candidates.map(candidate => candidate.frame.timestampEpochMs), [1070, 1071]);
  assert.ok(candidates.every(candidate => candidate.kind === "trailing"));
});

test("changed text, color, scrim or layout across the bracket fails", () => {
  const before = [observation(1000)];
  const changedText = revealed(1100, { regions: [region({ text: "Changed" })] });
  const changedColor = revealed(1100, { regions: [region({ foreground: [255, 255, 255, 1] })] });
  const changedScrim = revealed(1100, { scrim: "other scrim" });
  for (const after of [changedText, changedColor, changedScrim])
    assert.throws(() => bracketIntroFrames([frame(1050)], before, after, 1070), /text color or scrim changed/);
  const changedLayout = revealed(1100, { regions: [region({ bounds: [{ x: 1, y: 0, width: 100, height: 20 }] })] });
  assert.throws(() => bracketIntroFrames([frame(1050)], before, changedLayout, 1070), /changed title glyph layout/);
  const resized = revealed(1100, { regions: [region({ elementBounds: { x: 0, y: 2, width: 100, height: 22 },
    bounds: [{ x: 0, y: 2, width: 100, height: 20 }] })] });
  assert.throws(() => bracketIntroFrames([frame(1050)], before, resized, 1070), /changed title layout/);
});

test("a target that slides as one piece leaves its frame unsampled instead of failing", () => {
  // The preview source follows the island while the camera settles in the
  // console stage: box and glyphs move together, so no frame between the two
  // observations has a known glyph position.
  const slid = (epochMs) => observation(epochMs, { regions: [region({ elementBounds: { x: 0, y: 3, width: 100, height: 20 },
    bounds: [{ x: 0, y: 3, width: 100, height: 20 }] })] });
  assert.equal(bracketIntroFrames([frame(1050)], [observation(1000), slid(1100)], undefined, 1200).length, 0);
  const settled = bracketIntroFrames([frame(1050), frame(1150)], [observation(1000), slid(1100), slid(1200)], undefined, 1300);
  assert.deepEqual(settled.map(candidate => candidate.frame.id), ["frame-1150"]);
});

test("a sliding target still has its color checked and leaves the still targets sampled", () => {
  const status = region({ name: "status", selector: ".vx-launch-console__status", elementIndex: 0,
    elementBounds: { x: 0, y: 40, width: 80, height: 16 }, bounds: [{ x: 0, y: 40, width: 80, height: 16 }] });
  const at = (epochMs, titleY, foreground = [0, 0, 0, 1]) => observation(epochMs, { regions: [
    region({ foreground, elementBounds: { x: 0, y: titleY, width: 100, height: 20 }, bounds: [{ x: 0, y: titleY, width: 100, height: 20 }] }),
    status] });
  const [candidate] = bracketIntroFrames([frame(1050)], [at(1000, 0), at(1100, 3)], undefined, 1200);
  assert.deepEqual(candidate.before.regions.map(item => item.name), ["status"]);
  assert.deepEqual(candidate.after.regions.map(item => item.name), ["status"]);
  assert.throws(() => bracketIntroFrames([frame(1050)], [at(1000, 0), at(1100, 3, [1, 1, 1, 1])], undefined, 1200),
    /text color or scrim changed/);
});

test("a frame cannot be bracketed by the same observation on both sides", () => {
  const candidates = bracketIntroFrames([frame(1000)], [observation(1000)], undefined, 1100);
  assert.equal(candidates.length, 0);
});

test("Aurora can miss every swap between two painted intro observations", () => {
  const painted = [observation(1000), observation(1020)];
  const trailing = revealed(1040);
  const frames = [frame(990), frame(1050)];
  assert.equal(bracketIntroFrames(frames, painted, trailing, 1030).length, 0);
  assert.equal(introWindowMissed(frames, painted, trailing), true);
  assert.equal(introWindowMissed([frame(1010)], painted, trailing), false);
  assert.equal(introWindowMissed([frame(1035)], painted, trailing), false);
  assert.equal(introWindowMissed([], painted, trailing), false);
});
