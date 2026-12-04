// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { UI_FONT_FACES, UI_FONT_WAIT_MS, uiFontsSettled, useUiFontsReady, waitForUiFonts } from "./uiFonts";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

function fontSet(load: (font: string) => Promise<FontFace[]>, loaded = false) {
  return { load: vi.fn(load), check: vi.fn(() => loaded) };
}

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

describe("UI font faces (DL-01)", () => {
  it("asks for the two weights in use, in both MiSans families", () => {
    expect(UI_FONT_FACES).toEqual(['400 14px MiSans, "MiSans Latin"', '600 14px MiSans, "MiSans Latin"']);
    expect(UI_FONT_WAIT_MS).toBe(300);
  });

  it("is settled without the Font Loading API, and once both faces check as loaded", () => {
    expect(uiFontsSettled(undefined)).toBe(true);
    expect(uiFontsSettled(fontSet(() => new Promise(() => {}), true))).toBe(true);
    expect(uiFontsSettled(fontSet(() => new Promise(() => {}), false))).toBe(false);
    const partly = { load: vi.fn(), check: vi.fn((font: string) => font.startsWith("400")) };
    expect(uiFontsSettled(partly)).toBe(false);
    const broken = { load: vi.fn(), check: vi.fn(() => { throw new SyntaxError("bad font"); }) };
    expect(uiFontsSettled(broken)).toBe(false);
  });

  it("finishes when both faces load, before the deadline", async () => {
    const regular = deferred<FontFace[]>(), strong = deferred<FontFace[]>();
    const fonts = fontSet((font) => font.startsWith("400") ? regular.promise : strong.promise);
    const done = vi.fn();
    waitForUiFonts(done, fonts);
    expect(fonts.load.mock.calls.map(([font]) => font)).toEqual([...UI_FONT_FACES]);
    regular.resolve([]);
    await vi.advanceTimersByTimeAsync(0);
    expect(done).not.toHaveBeenCalled();
    strong.resolve([]);
    await vi.advanceTimersByTimeAsync(0);
    expect(done).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(UI_FONT_WAIT_MS);
    expect(done).toHaveBeenCalledTimes(1);
  });

  it("gives up waiting after 300 ms, and a failed face does not hold it", async () => {
    const hung = fontSet(() => new Promise(() => {}));
    const late = vi.fn();
    waitForUiFonts(late, hung);
    await vi.advanceTimersByTimeAsync(UI_FONT_WAIT_MS - 1);
    expect(late).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(late).toHaveBeenCalledTimes(1);

    const failing = fontSet(() => Promise.reject(new Error("network")));
    const failed = vi.fn();
    waitForUiFonts(failed, failing);
    await vi.advanceTimersByTimeAsync(0);
    expect(failed).toHaveBeenCalledTimes(1);
  });

  it("does nothing after cancel, and finishes at once without the API", async () => {
    const done = vi.fn();
    const cancel = waitForUiFonts(done, fontSet(() => new Promise(() => {})));
    cancel();
    await vi.advanceTimersByTimeAsync(UI_FONT_WAIT_MS * 2);
    expect(done).not.toHaveBeenCalled();
    const immediate = vi.fn();
    waitForUiFonts(immediate, undefined);
    expect(immediate).toHaveBeenCalledTimes(1);
  });

  it("holds the hook false until the faces arrive, then keeps it true", async () => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const faces = deferred<FontFace[]>();
    Object.defineProperty(document, "fonts", { configurable: true, value: fontSet(() => faces.promise) });
    const seen: boolean[] = [];
    function Probe() {
      seen.push(useUiFontsReady());
      return null;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => { root.render(createElement(Probe)); });
      expect(seen.at(-1)).toBe(false);
      await act(async () => { faces.resolve([]); await vi.advanceTimersByTimeAsync(0); });
      expect(seen.at(-1)).toBe(true);
      await act(async () => { await vi.advanceTimersByTimeAsync(UI_FONT_WAIT_MS); });
      expect(seen.at(-1)).toBe(true);
    } finally {
      act(() => root.unmount());
      delete (document as { fonts?: unknown }).fonts;
    }
  });
});

describe("font files and preloads (DL-01)", () => {
  const fontsCss = readFileSync("src/design/fonts.css", "utf8").replace(/\r\n/g, "\n");
  const indexHtml = readFileSync("index.html", "utf8").replace(/\r\n/g, "\n");
  const faces = [...fontsCss.matchAll(/@font-face\s*\{([^}]*)\}/g)].map((match) => match[1]);
  const misans = faces.filter((face) => /font-family:\s*"MiSans(?: Latin)?"/.test(face));

  it("declares MiSans at 400 and 600 only, with font-display: block", () => {
    expect(misans).toHaveLength(4);
    const weights = misans.map((face) => face.match(/font-weight:\s*([^;]+);/)?.[1].trim());
    expect(new Set(weights)).toEqual(new Set(["400", "600"]));
    for (const face of misans) expect(face).toMatch(/font-display:\s*block;/);
    const sources = new Set(misans.map((face) => face.match(/url\("([^"]+)"\)/)?.[1]));
    expect(sources).toEqual(new Set(["/fonts/MiSans-Regular.woff2", "/fonts/MiSans-Semibold.woff2"]));
  });

  it("preloads both MiSans files as CORS font requests", () => {
    for (const file of ["/fonts/MiSans-Regular.woff2", "/fonts/MiSans-Semibold.woff2"]) {
      const link = indexHtml.match(new RegExp(`<link[^>]*href="${file}"[^>]*>`))?.[0] ?? "";
      expect(link, file).toMatch(/rel="preload"/);
      expect(link, file).toMatch(/as="font"/);
      expect(link, file).toMatch(/type="font\/woff2"/);
      expect(link, file).toMatch(/\scrossorigin(?:[\s=>/])/);
      expect(() => readFileSync(`public${file}`), file).not.toThrow();
    }
    expect(indexHtml).not.toMatch(/MiSans-Medium/);
  });
});
