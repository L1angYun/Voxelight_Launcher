// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ErrorBanner, ErrorPanel } from "./ErrorSurface";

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
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("ErrorPanel", () => {
  it("announces the failure, folds the technical message, and retries", async () => {
    const onRetry = vi.fn();
    await act(async () => root.render(
      <ErrorPanel title="This page couldn't be shown" description="Try again." details="TypeError: boom"
        detailsLabel="Technical details" retryLabel="Retry" onRetry={onRetry} data-page-error="library" />,
    ));
    const panel = container.querySelector<HTMLElement>("section.vx-error-panel")!;
    expect(panel.getAttribute("role")).toBe("alert");
    expect(panel.dataset.pageError).toBe("library");
    expect(panel.querySelector("h1")?.textContent).toBe("This page couldn't be shown");
    const details = panel.querySelector("details")!;
    expect(details.open).toBe(false);
    expect(details.querySelector("summary")?.textContent).toBe("Technical details");
    expect(details.querySelector("code")?.textContent).toBe("TypeError: boom");
    // No decorative frames: one plain card, one icon, real buttons.
    expect(panel.querySelectorAll(".vx-error-panel__card")).toHaveLength(1);
    expect(panel.querySelector(".vx-error-panel__icon")?.getAttribute("aria-hidden")).toBe("true");
    const retry = panel.querySelector<HTMLButtonElement>("button.vx-button--primary")!;
    expect(retry.textContent).toBe("Retry");
    await act(async () => retry.click());
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("shows the technical message selected when the clipboard refuses", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => { throw new Error("denied"); }) } });
    await act(async () => root.render(
      <ErrorPanel title="Failed" details="TypeError: boom" retryLabel="Retry" onRetry={() => {}}
        copyLabel="Copy error details" copiedLabel="Copied" />,
    ));
    const copy = Array.from(container.querySelectorAll("button")).find(button => button.textContent === "Copy error details")!;
    await act(async () => copy.click());
    expect(copy.textContent).toBe("Copy error details");
    expect(container.querySelector("details")!.open).toBe(true);
    expect(window.getSelection()?.toString()).toBe("TypeError: boom");
  });

  it("copies the technical message and confirms it", async () => {
    vi.useFakeTimers();
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await act(async () => root.render(
      <ErrorPanel title="Failed" details="TypeError: boom" retryLabel="Retry" onRetry={() => {}}
        copyLabel="Copy error details" copiedLabel="Copied" />,
    ));
    const copy = Array.from(container.querySelectorAll("button")).find(button => button.textContent === "Copy error details")!;
    await act(async () => copy.click());
    expect(writeText).toHaveBeenCalledWith("TypeError: boom");
    expect(copy.textContent).toBe("Copied");
    await act(async () => { vi.advanceTimersByTime(1700); });
    expect(copy.textContent).toBe("Copy error details");
  });

  it("offers no copy action without a clipboard or a message", async () => {
    await act(async () => root.render(
      <ErrorPanel title="Failed" retryLabel="Retry" onRetry={() => {}} copyLabel="Copy error details" headingLevel={2} />,
    ));
    expect(container.querySelector("h2")?.textContent).toBe("Failed");
    expect(container.querySelector("details")).toBeNull();
    expect(container.querySelectorAll("button")).toHaveLength(1);
  });
  it("fits its slot without a full-viewport min-height or outer stroked frame", () => {
    const css = readFileSync("src/components/ui/error-surface.css", "utf8");
    expect(css).not.toContain("--shell-height");
    expect(css).toMatch(/\.vx-error-panel__card\s*\{[^}]*border:\s*0;[^}]*box-shadow:\s*none;/);
    expect(css).toMatch(/\.vx-error-panel__title\s*\{[^}]*font:\s*var\(--type-title\);/);
  });
});

describe("ErrorBanner", () => {
  it("states the failure with its next step beside it", async () => {
    await act(async () => root.render(
      <ErrorBanner message="Couldn't reach Modrinth." hint="Check the connection." actions={<button type="button">Retry</button>} />,
    ));
    const banner = container.querySelector<HTMLElement>(".vx-error-banner")!;
    expect(banner.classList.contains("vx-notice")).toBe(true);
    expect(banner.classList.contains("vx-notice--danger")).toBe(true);
    expect(banner.getAttribute("role")).toBe("alert");
    expect(banner.querySelector(".vx-error-banner__message")?.textContent).toBe("Couldn't reach Modrinth.");
    expect(banner.querySelector(".vx-error-banner__hint")?.textContent).toBe("Check the connection.");
    expect(banner.querySelector(".vx-notice__actions button")?.textContent).toBe("Retry");
  });
});
