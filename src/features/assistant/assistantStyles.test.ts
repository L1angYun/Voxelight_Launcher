import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "assistant.css"), "utf8")
  .replace(/\s+/g, " ");

describe("assistant stylesheet", () => {
  it("keeps the dialog in column flow while its display transitions closed", () => {
    expect(css).toMatch(/\.vx-assistant-dialog \{ [^}]*flex-direction: column;/);
    expect(css).toMatch(/\.vx-assistant-dialog\[open\] \{ display: flex; \}/);
    expect(css).not.toMatch(/\.vx-assistant-dialog\[open\] \{[^}]*flex-direction/);
  });

  it("keeps the message role on the secondary text tone", () => {
    expect(css).toMatch(/\.vx-assistant-message__role \{ color: var\(--text-secondary\);/);
  });
});
