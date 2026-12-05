#!/usr/bin/env node
/**
 * Regenerate src/visual/lattice/dotoCells.ts from the shipped Doto webfont.
 *
 * Doto's static Black (weight 900, ROND=0) instance is a dot-matrix face: its
 * glyphs sit on a 6x10 reference matrix whose dots are 90-unit squares inside
 * 100-unit cells (x = column * 100 + 5, y = row * 100 + 5 in font units). The
 * vertical origin in the table is the cap top, so row 0 is y = 605..695, rows
 * 0..6 are the 5x7 cap matrix (row 6 sits on the baseline), and row 7 is the
 * descender row at y = -95..-5. Doto's period, colon and Q use that row, so
 * the table keeps the rows the font actually uses instead of clipping them.
 *
 * The page loads the same public/fonts/Doto-Black.woff2 that the app loads,
 * through a real @font-face rule, draws each glyph at 1000px (one font unit is
 * one canvas pixel, one cell is exactly 100px) and samples the centre of every
 * cell. The woff2 is embedded as a data URL, so the script needs no dev server.
 *
 * Run: node scripts/extract-doto-cells.mjs
 */
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const FONT_PATH = resolve(ROOT, "public/fonts/Doto-Black.woff2");
const OUTPUT_PATH = resolve(ROOT, "src/visual/lattice/dotoCells.ts");

/** Every glyph the readouts can draw: figures, separators, space and Latin caps. */
const GLYPHS = [
  "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
  "%", ".", ":", "/", "-", " ",
  ..."ABCDEFGHIJKLMNOPQRSTUVWXYZ",
];

// Doto's design grid. The font is 1000 UPM, so one cell is exactly 100 units
// and one dot is the 90-unit square from +5 to +95 in both axes. The cap
// matrix is 5x7; the sampler inspects the full 6x10 reference matrix so a
// glyph that grew into the sidebearing or a deeper descender fails loudly
// instead of being silently clipped.
const UNITS_PER_EM = 1000;
const CELL_UNITS = 100;
const SAMPLE_COLUMNS = 6;
const SAMPLE_ROWS = 10;
const CAP_ROWS = 7;
const ADVANCE_CELLS = 6;
const FONT_SIZE = UNITS_PER_EM; // 1 canvas pixel per font unit
const CANVAS_WIDTH = 700;
const CANVAS_HEIGHT = 1450;
const BASELINE = 950;

async function extract() {
  const font = readFileSync(FONT_PATH).toString("base64");
  const browser = await chromium.launch({ headless: true });
  try {
    const context = await browser.newContext({ deviceScaleFactor: 1 });
    const page = await context.newPage();
    // The @font-face rule names the shipped file (as a data URL) exactly like
    // fonts.css names it, so canvas text uses the same static Black instance.
    await page.setContent(`<!doctype html>
<html><head><meta charset="utf-8"><style>
@font-face {
  font-family: "Doto";
  src: url("data:font/woff2;base64,${font}") format("woff2");
  font-weight: 900;
  font-style: normal;
  font-display: block;
}
html, body { margin: 0; background: transparent; }
</style></head><body></body></html>`, { waitUntil: "load" });

    const result = await page.evaluate(async ({ glyphs, fontSize, cellUnits, sampleColumns, sampleRows, adv, canvasWidth, canvasHeight, baseline }) => {
      await document.fonts.load(`900 ${fontSize}px "Doto"`);
      await document.fonts.ready;
      if (!document.fonts.check(`900 ${fontSize}px "Doto"`)) {
        throw new Error("Doto did not load; the browser fell back to another font.");
      }

      const canvas = document.createElement("canvas");
      canvas.width = canvasWidth;
      canvas.height = canvasHeight;
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      if (!ctx) throw new Error("A 2D canvas context is unavailable.");
      ctx.textAlign = "left";
      ctx.textBaseline = "alphabetic";
      ctx.fillStyle = "#000";

      const expectedAdvance = adv * cellUnits;
      const glyphsOut = [];
      const partial = [];
      for (const char of glyphs) {
        ctx.clearRect(0, 0, canvasWidth, canvasHeight);
        ctx.font = `900 ${fontSize}px "Doto"`;
        const measured = ctx.measureText(char).width;
        if (Math.abs(measured - expectedAdvance) > 0.5) {
          throw new Error(`Unexpected advance for ${JSON.stringify(char)}: ${measured}px, expected ${expectedAdvance}px.`);
        }
        ctx.fillText(char, 0, baseline);
        const pixels = ctx.getImageData(0, 0, canvasWidth, canvasHeight).data;
        const cells = [];
        for (let row = 0; row < sampleRows; row += 1) {
          for (let col = 0; col < sampleColumns; col += 1) {
            // Cell centre in canvas coordinates. Table row 0 is the cap top;
            // row 6 sits on the baseline and row 7 is the descender row.
            const x = Math.round(col * cellUnits + cellUnits / 2);
            const y = Math.round(baseline - (6 - row) * cellUnits - cellUnits / 2);
            const alpha = pixels[(y * canvasWidth + x) * 4 + 3];
            // A dot fills most of its cell, so a correctly aligned sample is
            // either empty or fully inked. A partial centre means the font's
            // design grid moved and must be investigated before writing a
            // table that would silently clip glyphs.
            if (alpha > 16 && alpha < 239) partial.push({ char, col, row, alpha });
            if (alpha > 127) cells.push([col, row]);
          }
        }
        glyphsOut.push({ char, cells });
      }
      return { glyphs: glyphsOut, partial };
    }, {
      glyphs: GLYPHS,
      fontSize: FONT_SIZE,
      cellUnits: CELL_UNITS,
      sampleColumns: SAMPLE_COLUMNS,
      sampleRows: SAMPLE_ROWS,
      adv: ADVANCE_CELLS,
      canvasWidth: CANVAS_WIDTH,
      canvasHeight: CANVAS_HEIGHT,
      baseline: BASELINE,
    });

    if (result.partial.length) {
      const first = result.partial[0];
      throw new Error(
        `Anti-aliased cell centres found at the presumed grid (first: ${JSON.stringify(first.char)} column ${first.col} row ${first.row}, alpha ${first.alpha}); `
        + "the font geometry no longer matches the 100-unit Doto grid.",
      );
    }

    const allCells = result.glyphs.flatMap(({ cells }) => cells);
    const maxColumn = Math.max(...allCells.map(([col]) => col));
    const maxRow = Math.max(...allCells.map(([, row]) => row));
    if (maxColumn >= ADVANCE_CELLS - 1) {
      throw new Error(`A glyph reaches column ${maxColumn}, outside Doto's ${ADVANCE_CELLS - 1}-column glyph matrix; the sidebearing would be lit.`);
    }
    if (maxRow >= SAMPLE_ROWS - 1) {
      throw new Error(`A glyph reaches row ${maxRow}, at the sampler edge; extend the canvas before trusting the table.`);
    }
    const gridWidth = maxColumn + 1;
    const gridHeight = maxRow + 1;
    const descenderRows = Math.max(0, gridHeight - CAP_ROWS);

    const rows = result.glyphs.map(({ char, cells }) => {
      const body = cells.map(([col, row]) => `[${col}, ${row}]`).join(", ");
      return `  ${JSON.stringify(char)}: [${body}],`;
    }).join("\n");

    const descenderNote = descenderRows
      ? ` plus ${descenderRows === 1 ? "one descender row" : `${descenderRows} descender rows`}`
      : "";
    const baselineNote = descenderRows
      ? `, row ${CAP_ROWS - 1} on the baseline and row ${gridHeight - 1} below it (period, colon and Q)`
      : "";
    const heightNote = descenderRows ? " (the descender row)" : "";
    const source = `// Generated by scripts/extract-doto-cells.mjs from public/fonts/Doto-Black.woff2.
// Do not edit by hand: rerun the extractor after replacing the font.
//
// Doto Black (static weight 900, ROND=0) on its ${gridWidth}x${CAP_ROWS} cap grid${descenderNote}. Cells are [column, row], with row 0 at the cap top${baselineNote}. The font's monospace advance is ${ADVANCE_CELLS} cells; column ${gridWidth} is the empty sidebearing.
export type DotoCell = readonly [column: number, row: number];
export type DotoGlyph = readonly DotoCell[];

/** Width of the lit-cell matrix (columns 0..${gridWidth - 1}); Doto's advance is one more cell. */
export const DOTO_GRID_WIDTH = ${gridWidth};
/** Height of the matrix: ${gridHeight} rows, row 0 cap top to row ${gridHeight - 1}${heightNote}. */
export const DOTO_GRID_HEIGHT = ${gridHeight};
/** Monospace advance in cells, matching Doto's ${ADVANCE_CELLS * CELL_UNITS}-unit advance at ${UNITS_PER_EM} UPM. */
export const DOTO_ADVANCE_CELLS = ${ADVANCE_CELLS};

export const DOTO_GLYPHS = {
${rows}
} as const satisfies Record<string, DotoGlyph>;
`;

    writeFileSync(OUTPUT_PATH, source);
    const cellCounts = new Map(result.glyphs.map(({ char, cells }) => [char, cells.length]));
    console.log(`Wrote ${OUTPUT_PATH}`);
    console.log(`  ${result.glyphs.length} glyphs, ${gridWidth}x${gridHeight} grid, ${ADVANCE_CELLS}-cell advance`);
    console.log(`  '0' = ${cellCounts.get("0")} cells, '5' = ${cellCounts.get("5")} cells`);
    if (cellCounts.get("0") !== 12 || cellCounts.get("5") !== 18) {
      console.warn("  WARNING: the plan expects '0' = 12 and '5' = 18; verify the font before updating the test.");
    }
  } finally {
    await browser.close();
  }
}

extract().catch((error) => {
  console.error(error instanceof Error ? error.stack ?? error.message : error);
  process.exitCode = 1;
});
