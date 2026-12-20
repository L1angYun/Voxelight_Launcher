// SPDX-License-Identifier: GPL-3.0-only
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { relativeLuminance, toOklch } from "../design/color";
import {
  BACKDROP_GRID_COLUMNS,
  BACKDROP_GRID_ROWS,
  BACKDROP_SCRIM,
  LEFT_SCRIM_STOPS,
  NEUTRAL_DARK_TINT,
  compositeBackdrop,
  compositeBackdropGrid,
  parseInk,
  photoBarTint,
  scrimStyle,
  type BackdropScrim,
} from "./backgroundBackdrop";

const WIDTH = BACKDROP_GRID_COLUMNS * 4;
const HEIGHT = BACKDROP_GRID_ROWS * 4;

function solid(r: number, g: number, b: number) {
  const pixels = new Uint8ClampedArray(WIDTH * HEIGHT * 4);
  for (let index = 0; index < pixels.length; index += 4) pixels.set([r, g, b, 255], index);
  return pixels;
}

const DARK: BackdropScrim = {
  ink: [7, 8, 11],
  dim: 0.35,
  top: BACKDROP_SCRIM.top,
  shell: BACKDROP_SCRIM.shell,
  left: BACKDROP_SCRIM.left,
  shellHeight: 82,
  fade: 48,
  viewportHeight: 900,
};

function luminance(byte: number) {
  const channel = byte / 255;
  return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
}

const cell = (row: number, column: number) => row * BACKDROP_GRID_COLUMNS + column;

describe("background backdrop grid", () => {
  it("lets calm photos tint the panel and protects small text from extreme patches", () => {
    for (const light of [true, false]) {
      const ink: BackdropScrim["ink"] = light ? [243, 241, 235] : DARK.ink;
      const scrim = { ...DARK, ink, dim: 0 };
      const pixels = light ? solid(180, 224, 242) : solid(14, 23, 32);
      const calm = compositeBackdrop(pixels, WIDTH, HEIGHT, scrim).panelFrost;
      expect(calm).toBeLessThanOrEqual(65);
      pixels.set(light ? [0, 0, 0, 255] : [255, 255, 255, 255], pixels.length - 4);
      expect(compositeBackdrop(pixels, WIDTH, HEIGHT, scrim).panelFrost).toBe(90);
    }
  });

  it("measures a white photo under the dim alone where no band reaches", () => {
    const grid = compositeBackdropGrid(solid(255, 255, 255), WIDTH, HEIGHT, DARK);
    expect(grid).toHaveLength(BACKDROP_GRID_COLUMNS * BACKDROP_GRID_ROWS);
    // Right side, middle of the window: 255 dimmed 35% toward the ink.
    const expected = 0.2126 * luminance(255 - 248 * 0.35) + 0.7152 * luminance(255 - 247 * 0.35) + 0.0722 * luminance(255 - 244 * 0.35);
    expect(grid[cell(9, 31)]).toBeCloseTo(expected, 2);
  });

  it("darkens the top band and the launch side the way the CSS paints them", () => {
    const grid = compositeBackdropGrid(solid(255, 255, 255), WIDTH, HEIGHT, DARK);
    expect(grid[cell(0, 31)]).toBeLessThan(grid[cell(9, 31)]);
    expect(grid[cell(9, 0)]).toBeLessThan(grid[cell(9, 20)]);
    expect(grid[cell(9, 20)]).toBeLessThan(grid[cell(9, 31)] + 1e-6);
  });

  it("keeps the brightest sample of a cell", () => {
    const pixels = solid(0, 0, 0);
    // One bright sample in the cell at row 9, column 31.
    const x = 31 * 4 + 1;
    const y = 9 * 4 + 2;
    pixels.set([255, 255, 255, 255], (y * WIDTH + x) * 4);
    const grid = compositeBackdropGrid(pixels, WIDTH, HEIGHT, DARK);
    expect(grid[cell(9, 31)]).toBeGreaterThan(0.3);
    expect(grid[cell(9, 30)]).toBeLessThan(0.01);
  });

  it("follows a light theme's ink", () => {
    const grid = compositeBackdropGrid(solid(0, 0, 0), WIDTH, HEIGHT, { ...DARK, ink: [243, 241, 235] });
    // Black under a light ink lifts most at the top band.
    expect(grid[cell(0, 31)]).toBeGreaterThan(grid[cell(9, 31)]);
  });

  it("parses the ink token", () => {
    expect(parseInk("#07080b")).toEqual([7, 8, 11]);
    expect(parseInk(" #fff ")).toEqual([255, 255, 255]);
    expect(parseInk("rgb(243, 241, 235)")).toEqual([243, 241, 235]);
    expect(parseInk("Canvas")).toBeNull();
  });

  it("is the scrim home-background.css paints", () => {
    const css = readFileSync("src/app/home-background.css", "utf8");
    const style = scrimStyle();
    for (const name of Object.keys(style)) expect(css).toContain(`var(${name})`);
    expect(style["--background-scrim-top"]).toBe(String(BACKDROP_SCRIM.top));
    // The left band's stop positions match LEFT_SCRIM_STOPS.
    const left = /linear-gradient\(90deg,([\s\S]*?)transparent (\d+)%\)/.exec(css);
    expect(left).not.toBeNull();
    const positions = [...left![1].matchAll(/\)\s*(\d+)%/g)].map(match => Number(match[1]) / 100);
    expect([...positions, Number(left![2]) / 100]).toEqual([...LEFT_SCRIM_STOPS]);
    // The band behind the top bar stays light enough for the photo to read through it.
    expect(BACKDROP_SCRIM.top).toBeLessThanOrEqual(0.4);
  });

  it("averages the colour under the top bar", () => {
    const pixels = solid(0, 0, 0);
    // Paint the rows above the bar's bottom (82 of 900 px) blue.
    const rows = Math.floor((82 / 900) * HEIGHT);
    for (let y = 0; y < rows; y++) for (let x = 0; x < WIDTH; x++) pixels.set([40, 90, 220, 255], (y * WIDTH + x) * 4);
    const { barColor } = compositeBackdrop(pixels, WIDTH, HEIGHT, DARK);
    expect(barColor[2]).toBeGreaterThan(barColor[0] * 2);
  });

  it("tints the dark bar with the photo's hue, never brighter than the neutral panel", () => {
    const blue = photoBarTint([60, 110, 170]);
    expect(blue).not.toBe(NEUTRAL_DARK_TINT);
    expect(relativeLuminance(blue)).toBeLessThanOrEqual(relativeLuminance(NEUTRAL_DARK_TINT) + 1e-6);
    expect(Math.abs(toOklch(blue).h - toOklch("#3c6eaa").h)).toBeLessThan(25);
    const warm = photoBarTint([200, 120, 90]);
    expect(relativeLuminance(warm)).toBeLessThanOrEqual(relativeLuminance(NEUTRAL_DARK_TINT) + 1e-6);
    // A grey photo keeps the neutral panel.
    expect(photoBarTint([128, 128, 128])).toBe(NEUTRAL_DARK_TINT);
  });
});
