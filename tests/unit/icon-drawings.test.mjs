// SPDX-License-Identifier: GPL-3.0-only
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { iconDrawings, pixelCube } from "../../src-tauri/icons/source/drawings.mjs";

for (const [file, drawing] of Object.entries(iconDrawings())) {
  test(`${file} has finite coordinates and matches the shipped drawing`, () => {
    assert.doesNotMatch(drawing, /NaN|Infinity/);
    const svg = new URL(`../../src-tauri/icons/source/${file}`, import.meta.url);
    assert.equal(readFileSync(svg, "utf8").replaceAll("\r\n", "\n"), drawing);
  });
}

test("pixel cubes reject an invalid rim row before emitting a path", () => {
  assert.throws(() => pixelCube({ N: 16, x0: 1, H: 8, ks: [0, NaN, 1] }), RangeError);
});
