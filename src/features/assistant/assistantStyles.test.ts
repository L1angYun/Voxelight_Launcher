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

  it("fixes the dialog at 800×640 and the header at 64", () => {
    expect(css).toMatch(/\.vx-assistant-dialog \{ [^}]*--assistant-height: min\(640px, calc\(100dvh - var\(--space-7\) - var\(--space-6\)\)\);/);
    expect(css).toMatch(/\.vx-assistant-dialog \{ [^}]*width: min\(var\(--dialog-width-xl\), calc\(100vw - var\(--space-6\)\)\);/);
    expect(css).toMatch(/\.vx-assistant-dialog \{ [^}]*height: var\(--assistant-height\);/);
    expect(css).toMatch(/\.vx-assistant-dialog \.vx-dialog__header \{ [^}]*block-size: var\(--space-8\);/);
    expect(css).toMatch(/\.vx-assistant-dialog \.vx-dialog__header p \{ [^}]*font-family: var\(--font-mono\);/);
  });

  it("keeps a wide table, code block or long word inside the message column", () => {
    // A grid track sized auto grows to its widest child; minmax(0, 1fr) lets the
    // table and code blocks scroll inside the column instead.
    expect(css).toMatch(/\.vx-assistant-message__content \{ [^}]*grid-template-columns: minmax\(0, 1fr\);/);
  });

  it("keeps the message role on the secondary text tone", () => {
    expect(css).toMatch(/\.vx-assistant-message__role \{ color: var\(--text-secondary\);/);
  });

  it("writes Lumen's answers on the well and puts only what was sent in a bubble", () => {
    expect(css).not.toMatch(/\.vx-assistant-message \{ [^}]*background:/);
    expect(css).toMatch(/\.vx-assistant-message--user \{ [^}]*background: var\(--fill-selected\);/);
    expect(css).not.toMatch(/\.vx-assistant-message \{ [^}]*border: 1px solid/);
    // Without fills the sent bubble keeps an outline; Lumen's answers need none.
    expect(css).toMatch(/\[data-high-contrast="true"\] \.vx-assistant-message--user,/);
    expect(css).not.toMatch(/\[data-high-contrast="true"\] \.vx-assistant-message,/);
  });

  it("moves the approval focus ring from the heading to the card", () => {
    expect(css).toMatch(/\.vx-assistant-approval h3:focus \{ outline: none; \}/);
    expect(css).toMatch(/\.vx-assistant-approval:has\(h3:focus-visible\) \{ border-color: var\(--warning\); box-shadow: inset 0 0 0 1px var\(--warning\); \}/);
    expect(css).toMatch(/@media \(forced-colors: active\) \{ .*?\.vx-assistant-approval:has\(h3:focus\) \{ outline: 2px solid Highlight; \}/);
  });

  it("keeps the approval between the transcript and composer with only its list scrolling", () => {
    expect(css).toMatch(/\.vx-assistant-transcript-box \{ [^}]*flex: 1 1 0; min-width: 0; min-height: var\(--space-8\);/);
    expect(css).toMatch(/\.vx-assistant-approval \{ [^}]*max-height: var\(--assistant-approval-max\); min-height: 0; overflow: hidden;/);
    expect(css).toMatch(/\.vx-assistant-approval__list \{ [^}]*flex: 1 1 auto; [^}]*min-height: 0; [^}]*overflow-y: auto;/);
    expect(css).toMatch(/\.vx-assistant-approval > \.vx-action-row \{ flex: none; padding-top: var\(--space-2\); border-top: var\(--rule\); \}/);
    expect(css).toMatch(/\.vx-assistant-composer \{ [^}]*flex: none;/);
    expect(css).toMatch(/\.vx-assistant-approval\[data-present="false"\] \{ transition-timing-function: var\(--ease-symmetric\); height: 0; margin-block-start: calc\(-1 \* var\(--space-2\)\); padding-block: 0; border-block-width: 0; opacity: 0; \}/);
  });

  it("explains the locked composer in a 32 line above the textarea", () => {
    expect(css).toMatch(/\.vx-assistant-locked \{ [^}]*align-items: center; [^}]*block-size: var\(--control-sm\);/);
    expect(css).toMatch(/\.vx-assistant-locked \{ [^}]*color: var\(--text-secondary\); [^}]*font: var\(--type-meta\);/);
    expect(css).toMatch(/\.vx-assistant-locked\[data-present="false"\] \{ transition-timing-function: var\(--ease-symmetric\); block-size: 0; margin-block-end: calc\(-1 \* var\(--space-2\)\); opacity: 0; \}/);
    expect(css).toMatch(/\.vx-assistant-composer textarea \{ [^}]*resize: none;/);
    expect(css).toMatch(/\.vx-assistant-composer textarea \{ [^}]*max-height: calc\(var\(--lh-body\) \* 4 \+ var\(--space-2\)\);/);
  });

  it("floats the jump-to-latest control over the well instead of pushing content down", () => {
    expect(css).toMatch(/\.vx-assistant-jump \{ [^}]*position: absolute; [^}]*inset-block-end: var\(--space-2\); [^}]*inset-inline-end: var\(--space-2\);/);
    expect(css).toMatch(/\.vx-assistant-jump \{ [^}]*opacity: 0;[^}]*pointer-events: none;/);
    expect(css).toMatch(/\.vx-assistant-jump\[data-visible="true"\] \{ opacity: 1; pointer-events: auto; \}/);
  });

  it("settles new chat content with an opacity-only entrance", () => {
    for (const name of [
      "vx-assistant-message-in",
      "vx-assistant-error-in",
    ]) {
      const block = new RegExp(`@keyframes\\s+${name}\\s*\\{(.*?)\\}\\s*\\}`).exec(css)?.[1] ?? "";
      expect(block, name).toContain("opacity:");
      expect(block, name).not.toContain("transform");
      expect(block, name).not.toContain("scale(");
    }
  });
});
