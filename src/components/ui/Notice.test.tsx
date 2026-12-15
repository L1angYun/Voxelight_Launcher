// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { Notice } from "./Notice";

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

describe("Notice", () => {
  it.each([
    { tone: "info", iconClass: "lucide-info", role: "status" },
    { tone: "success", iconClass: "lucide-circle-check", role: "status" },
    { tone: "warning", iconClass: "lucide-triangle-alert", role: "status" },
    { tone: "danger", iconClass: "lucide-circle-alert", role: "alert" },
  ] as const)("renders the $tone tone with a 16px semantic icon and automatic $role role", async ({ tone, iconClass, role }) => {
    await act(async () => root.render(
      <Notice tone={tone} title="Heads up" actions={<button type="button">Action</button>} data-notice={tone}>
        Details
      </Notice>,
    ));
    const notice = container.querySelector<HTMLElement>(".vx-notice")!;
    expect(notice.classList.contains(`vx-notice--${tone}`)).toBe(true);
    expect(notice.dataset.tone).toBe(tone);
    expect(notice.dataset.notice).toBe(tone);
    expect(notice.getAttribute("role")).toBe(role);

    const iconWrap = notice.querySelector(".vx-notice__icon")!;
    expect(iconWrap.getAttribute("aria-hidden")).toBe("true");
    const svg = iconWrap.querySelector("svg")!;
    expect(svg.getAttribute("class")).toContain(iconClass);
    expect(svg.getAttribute("width")).toBe("16");
    expect(svg.getAttribute("height")).toBe("16");

    expect(notice.querySelector(".vx-notice__title")?.textContent).toBe("Heads up");
    expect(notice.querySelector(".vx-notice__body")?.textContent).toBe("Details");
    expect(notice.querySelector(".vx-notice__actions button")?.textContent).toBe("Action");
  });

  it("supports explicit live overrides (alert, status, off)", async () => {
    await act(async () => root.render(<Notice tone="info" live="alert">Urgent</Notice>));
    expect(container.querySelector(".vx-notice")?.getAttribute("role")).toBe("alert");

    await act(async () => root.render(<Notice tone="danger" live="status">Soft</Notice>));
    expect(container.querySelector(".vx-notice")?.getAttribute("role")).toBe("status");

    await act(async () => root.render(<Notice tone="danger" live="off">Static</Notice>));
    expect(container.querySelector(".vx-notice")?.hasAttribute("role")).toBe(false);
  });

  it("offers a quiet close control only when the notice can be dismissed", async () => {
    let dismissed = 0;
    await act(async () => root.render(
      <Notice tone="danger" title="Game crashed" dismissLabel="Dismiss crash notice" onDismiss={() => { dismissed += 1; }}>Details</Notice>,
    ));
    const close = container.querySelector<HTMLButtonElement>(".vx-notice > .vx-notice__dismiss")!;
    expect(close.getAttribute("aria-label")).toBe("Dismiss crash notice");
    expect(close.getAttribute("title")).toBe("Dismiss crash notice");
    expect(close.classList.contains("vx-button--ghost")).toBe(true);
    expect(close.classList.contains("vx-button--icon")).toBe(true);
    expect(close.classList.contains("vx-button--sm")).toBe(true);
    expect(close.querySelector("svg")?.getAttribute("width")).toBe("14");
    await act(async () => close.click());
    expect(dismissed).toBe(1);

    await act(async () => root.render(<Notice tone="danger" title="Game crashed">Details</Notice>));
    expect(container.querySelector(".vx-notice__dismiss")).toBeNull();
  });

  it("absorbs .vx-inline-notice and keeps high-contrast and forced-colors overrides", () => {
    const css = readFileSync("src/components/ui/notice.css", "utf8");
    expect(css).toContain(".vx-inline-notice");
    expect(css).toMatch(/\[data-high-contrast="true"\]\s*\.vx-notice/);
    expect(css).toMatch(/@media\s*\(forced-colors:\s*active\)/);
  });
});
