// SPDX-License-Identifier: GPL-3.0-only
//
// Builds the app icon from src-tauri/icons/source/drawings.mjs:
// 1. writes each drawing as an SVG next to it (master.svg and s16.svg to s64.svg), so the
//    drawings can be read and reviewed as pictures;
// 2. renders every size from its own drawing in Chromium (the master for 128 and 256 px);
// 3. writes src-tauri/icons/icon.ico (PNG entries, 16 to 256 px, including the 30 and 36 px
//    taskbar sizes of 125% and 150% scaling), 32x32.png and 128x128.png, and the installer's
//    installer.ico, uninstaller.ico and header.bmp (requires Python with Pillow).
//   node scripts/build-icons.mjs
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { chromium } from "@playwright/test";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const icons = path.join(root, "src-tauri", "icons");
const source = path.join(icons, "source");
const assets = path.join(root, "src-tauri", "installer", "windows", "assets");
const ICO_SIZES = [16, 20, 24, 30, 32, 36, 40, 48, 64, 128, 256];

const { iconDrawings } = await import(pathToFileURL(path.join(source, "drawings.mjs")).href);
const drawings = iconDrawings();
for (const [name, svg] of Object.entries(drawings)) fs.writeFileSync(path.join(source, name), svg);

/** A size's own drawing, or the master for the sizes above the small drawings. */
const drawingFor = size => (drawings[`s${size}.svg`] ? `s${size}.svg` : "master.svg");

async function render(page, size) {
  const src = `data:image/svg+xml;base64,${Buffer.from(drawings[drawingFor(size)]).toString("base64")}`;
  await page.setViewportSize({ width: size, height: size });
  await page.setContent(`<html><body style="margin:0;background:transparent"><img src="${src}" width="${size}" height="${size}" style="display:block"></body></html>`);
  await page.waitForFunction(() => document.images[0].complete && document.images[0].naturalWidth > 0);
  return page.screenshot({ omitBackground: true, clip: { x: 0, y: 0, width: size, height: size } });
}

/** An ICO file whose entries are the PNGs as they are; Windows reads PNG entries at every size. */
function ico(entries) {
  const header = Buffer.alloc(6 + 16 * entries.length);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(entries.length, 4);
  let offset = header.length;
  entries.forEach(({ size, png }, i) => {
    const at = 6 + 16 * i;
    header.writeUInt8(size >= 256 ? 0 : size, at);
    header.writeUInt8(size >= 256 ? 0 : size, at + 1);
    header.writeUInt16LE(1, at + 4);
    header.writeUInt16LE(32, at + 6);
    header.writeUInt32LE(png.length, at + 8);
    header.writeUInt32LE(offset, at + 12);
    offset += png.length;
  });
  return Buffer.concat([header, ...entries.map(entry => entry.png)]);
}

const browser = await chromium.launch();
try {
  const page = await browser.newPage({ deviceScaleFactor: 1 });
  const entries = [];
  for (const size of ICO_SIZES) entries.push({ size, png: await render(page, size) });
  const icon = ico(entries);
  fs.writeFileSync(path.join(icons, "icon.ico"), icon);
  fs.writeFileSync(path.join(icons, "32x32.png"), entries.find(entry => entry.size === 32).png);
  fs.writeFileSync(path.join(icons, "128x128.png"), entries.find(entry => entry.size === 128).png);
  fs.writeFileSync(path.join(assets, "installer.ico"), icon);
  fs.writeFileSync(path.join(assets, "uninstaller.ico"), icon);
  execFileSync("python", [path.join(root, "scripts", "generate-installer-assets.py"), "--header-only"], { windowsHide: true });
  console.log(`icon.ico: ${ICO_SIZES.map(size => `${size} from ${drawingFor(size)}`).join(", ")}`);
} finally {
  await browser.close();
}
