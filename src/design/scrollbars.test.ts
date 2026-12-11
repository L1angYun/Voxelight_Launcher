// SPDX-License-Identifier: GPL-3.0-only
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

function cssFiles(dir: string): string[] {
  return readdirSync(dir).flatMap(name => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? cssFiles(path) : path.endsWith(".css") ? [path] : [];
  });
}

describe("scrollbars", () => {
  it("are drawn only by the WebKit pseudo-elements, so Windows never adds arrow buttons", () => {
    // Chromium ignores ::-webkit-scrollbar wherever scrollbar-color or a visible
    // scrollbar-width applies (both inherit) and draws the system bar instead.
    const offenders = cssFiles("src").flatMap(file => readFileSync(file, "utf8").split(/\r?\n/)
      .map((line, index) => ({ file, line: index + 1, text: line.trim() }))
      .filter(({ text }) => /(^|[\s;{])scrollbar-color\s*:/.test(text)
        || /(^|[\s;{])scrollbar-width\s*:(?!\s*none\b)/.test(text)));
    expect(offenders).toEqual([]);
    const global = readFileSync("src/design/global.css", "utf8");
    expect(global).toMatch(/::-webkit-scrollbar-button \{ display: none;/);
  });
});
