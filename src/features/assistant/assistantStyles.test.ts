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

  it("moves the approval focus ring from the heading to the card", () => {
    expect(css).toMatch(/\.vx-assistant-approval h3:focus \{ outline: none; \}/);
    expect(css).toMatch(/\.vx-assistant-approval:has\(h3:focus-visible\) \{ border-color: var\(--warning\); box-shadow: inset 0 0 0 1px var\(--warning\); \}/);
    expect(css).toMatch(/@media \(forced-colors: active\) \{ .*?\.vx-assistant-approval:has\(h3:focus\) \{ outline: 2px solid Highlight; \}/);
  });

  it("keeps the approval between the transcript and composer with only its list scrolling", () => {
    expect(css).toMatch(/\.vx-assistant-transcript \{ [^}]*flex: 1 1 0; min-height: 6rem;/);
    expect(css).toMatch(/\.vx-assistant-approval \{ [^}]*display: flex; flex-direction: column; flex: 0 1 auto; min-height: 0; overflow: hidden;/);
    expect(css).toMatch(/\.vx-assistant-approval__list \{ [^}]*flex: 1 1 auto; min-height: 0; overflow-y: auto;/);
    expect(css).toMatch(/\.vx-assistant-approval > \.vx-action-row \{ flex: none; padding-top: var\(--space-2\); border-top: var\(--rule-dotted\); \}/);
  });
});
