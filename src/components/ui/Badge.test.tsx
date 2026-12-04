// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { Badge } from "./Badge";
import { Chip } from "./Chip";
import { Kbd } from "./Kbd";

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe("Badge", () => {
  it("defaults to neutral soft and exposes tone/variant classes", async () => {
    await act(async () => root.render(<Badge className="custom-badge">Beta</Badge>));
    const badge = container.querySelector<HTMLElement>(".vx-badge")!;
    expect(badge.textContent).toBe("Beta");
    expect(badge.classList.contains("vx-badge--neutral")).toBe(true);
    expect(badge.classList.contains("vx-badge--soft")).toBe(true);
    expect(badge.classList.contains("custom-badge")).toBe(true);
    expect(badge.dataset.tone).toBe("neutral");
    expect(badge.dataset.variant).toBe("soft");
  });

  it("supports all five tones and soft/outline variants", async () => {
    for (const tone of ["neutral", "info", "success", "warning", "danger"] as const) {
      for (const variant of ["soft", "outline"] as const) {
        await act(async () => root.render(<Badge tone={tone} variant={variant}>{tone}</Badge>));
        const badge = container.querySelector<HTMLElement>(".vx-badge")!;
        expect(badge.classList.contains(`vx-badge--${tone}`)).toBe(true);
        expect(badge.classList.contains(`vx-badge--${variant}`)).toBe(true);
        expect(badge.dataset.tone).toBe(tone);
        expect(badge.dataset.variant).toBe(variant);
      }
    }
  });

  it("keeps high-contrast and forced-colors borders in @layer overrides", () => {
    const css = readFileSync("src/components/ui/badge.css", "utf8");
    expect(css).toMatch(/\[data-high-contrast="true"\]\s*\.vx-badge\s*\{[^}]*border:\s*1px solid currentColor/);
    expect(css).toMatch(/@media\s*\(forced-colors:\s*active\)\s*\{[\s\S]*\.vx-badge\s*\{[^}]*border:\s*1px solid CanvasText/);
  });
});

describe("Chip", () => {
  it("renders a non-removable pill when onRemove is omitted", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    await act(async () => root.render(
      <I18nextProvider i18n={i18n}>
        <Chip label="Fabric" />
      </I18nextProvider>,
    ));
    const chip = container.querySelector<HTMLElement>(".vx-chip")!;
    expect(chip.textContent).toBe("Fabric");
    expect(chip.classList.contains("vx-chip--removable")).toBe(false);
    expect(chip.querySelector("button")).toBeNull();
  });

  it("uses localized default removeLabel, custom removeLabel, and handles click/Backspace/Delete", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    const onRemove = vi.fn();
    await act(async () => root.render(
      <I18nextProvider i18n={i18n}>
        <Chip label="Sodium" onRemove={onRemove} />
      </I18nextProvider>,
    ));
    const removeButton = container.querySelector<HTMLButtonElement>("button.vx-chip__remove")!;
    expect(removeButton.classList.contains("vx-button")).toBe(false);
    expect(removeButton.getAttribute("aria-label")).toBe("Remove");
    expect(removeButton.querySelector("svg")?.getAttribute("width")).toBe("12");

    await act(async () => removeButton.click());
    expect(onRemove).toHaveBeenCalledTimes(1);

    await act(async () => {
      removeButton.dispatchEvent(new KeyboardEvent("keydown", { key: "Backspace", bubbles: true, cancelable: true }));
      removeButton.dispatchEvent(new KeyboardEvent("keydown", { key: "Delete", bubbles: true, cancelable: true }));
    });
    expect(onRemove).toHaveBeenCalledTimes(3);

    await act(async () => root.render(
      <I18nextProvider i18n={i18n}>
        <Chip label="Iris" onRemove={onRemove} removeLabel="Remove Iris filter" />
      </I18nextProvider>,
    ));
    expect(container.querySelector("button.vx-chip__remove")?.getAttribute("aria-label")).toBe("Remove Iris filter");
  });

  it("does not fire onRemove when disabled", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;
    const onRemove = vi.fn();
    await act(async () => root.render(
      <I18nextProvider i18n={i18n}>
        <Chip label="Locked" onRemove={onRemove} disabled />
      </I18nextProvider>,
    ));
    const chip = container.querySelector<HTMLElement>(".vx-chip")!;
    const button = container.querySelector<HTMLButtonElement>("button.vx-chip__remove")!;
    expect(chip.dataset.disabled).toBe("true");
    expect(button.disabled).toBe(true);
    await act(async () => {
      button.click();
      chip.dispatchEvent(new KeyboardEvent("keydown", { key: "Delete", bubbles: true, cancelable: true }));
    });
    expect(onRemove).not.toHaveBeenCalled();
  });
});

describe("Kbd", () => {
  it("renders a <kbd> element with vx-kbd styling class", async () => {
    await act(async () => root.render(<Kbd className="extra-key">Ctrl</Kbd>));
    const kbd = container.querySelector<HTMLElement>("kbd.vx-kbd")!;
    expect(kbd.tagName).toBe("KBD");
    expect(kbd.classList.contains("extra-key")).toBe(true);
    expect(kbd.textContent).toBe("Ctrl");
  });
});
