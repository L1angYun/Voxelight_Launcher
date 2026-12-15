// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { LoadingSwap } from "./LoadingSwap";

const appearance = vi.hoisted(() => ({ effects: "lite", reducedMotion: true }));
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));
let root: Root, container: HTMLDivElement;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  appearance.reducedMotion = true;
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.unstubAllGlobals(); });

it("keeps the outgoing content in place but inert under the placeholder while loading", async () => {
  await act(async () => root.render(<LoadingSwap loading placeholder={<p id="skeleton">Loading</p>}><button id="old">Old row</button></LoadingSwap>));
  const swap = container.querySelector<HTMLElement>(".vx-loading-swap")!;
  expect(swap.hasAttribute("data-loading")).toBe(true);
  expect(container.querySelector("#old")).not.toBeNull();
  expect(container.querySelector(".vx-loading-swap__content")!.hasAttribute("inert")).toBe(true);
  expect(container.querySelector(".vx-loading-swap__placeholder #skeleton")).not.toBeNull();

  await act(async () => root.render(<LoadingSwap loading={false} placeholder={<p id="skeleton">Loading</p>}><button id="new">New row</button></LoadingSwap>));
  expect(swap.hasAttribute("data-loading")).toBe(false);
  expect(container.querySelector(".vx-loading-swap__content")!.hasAttribute("inert")).toBe(false);
  expect(container.querySelector("#new")).not.toBeNull();
});

it("keeps a placeholder unseen at first, so a quick answer never flashes one", async () => {
  appearance.reducedMotion = false;
  // Mounted and read in one synchronous step: no frame can run in between,
  // however long a busy machine takes to get to the first one.
  act(() => root.render(<LoadingSwap loading placeholder={<p id="skeleton">Loading</p>}><p>Rows</p></LoadingSwap>));
  const placeholder = container.querySelector<HTMLElement>(".vx-loading-swap__placeholder")!;
  expect(placeholder.style.opacity).toBe("0");
  await vi.waitFor(() => expect(placeholder.style.opacity).toBe("1"), { timeout: 3000 });
});

it("fades a placeholder in when loading starts after mount", async () => {
  await act(async () => root.render(<LoadingSwap loading={false} placeholder={<p id="skeleton">Loading</p>}><p>Rows</p></LoadingSwap>));
  expect(container.querySelector("#skeleton")).toBeNull();
  // Read the opacity the placeholder is inserted with: the observer runs as a
  // microtask, before any animation frame, so a slow machine cannot let the
  // fade finish before the check.
  const inserted: string[] = [];
  const observer = new MutationObserver(records => {
    for (const record of records) for (const node of record.addedNodes)
      if (node instanceof HTMLElement && node.classList.contains("vx-loading-swap__placeholder")) inserted.push(node.style.opacity);
  });
  observer.observe(container, { childList: true, subtree: true });
  await act(async () => root.render(<LoadingSwap loading placeholder={<p id="skeleton">Loading</p>}><p>Rows</p></LoadingSwap>));
  observer.disconnect();
  const placeholder = container.querySelector<HTMLElement>(".vx-loading-swap__placeholder")!;
  expect(placeholder.querySelector("#skeleton")).not.toBeNull();
  // It starts transparent (motion's initial pose) rather than popping in.
  expect(inserted).toHaveLength(1);
  expect(Number(inserted[0])).toBeLessThan(1);
});
