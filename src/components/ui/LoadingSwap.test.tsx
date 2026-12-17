// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { parse } from "postcss";
import { MotionConfig } from "motion/react";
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

it("keeps a placeholder out of the layout while it waits, so a quick answer never moves the panel", async () => {
  appearance.reducedMotion = false;
  act(() => root.render(<LoadingSwap loading placeholder={<p id="skeleton">Loading</p>}><p>Rows</p></LoadingSwap>));
  const placeholder = container.querySelector<HTMLElement>(".vx-loading-swap__placeholder")!;
  // Unseen and without height: a panel around it keeps the height it has.
  expect(placeholder.hasAttribute("data-waiting")).toBe(true);
  const waiting: Record<string, string> = {};
  parse(readFileSync("src/components/ui/loading-swap.css", "utf8")).walkRules((rule) => {
    if (!rule.selectors.some(selector => selector.trim() === ".vx-loading-swap__placeholder[data-waiting]")) return;
    rule.walkDecls((declaration) => { waiting[declaration.prop] = declaration.value; });
  });
  expect(waiting["block-size"]).toBe("0");
  expect(waiting.overflow).toBe("clip");
  // Once the wait is over it takes its place as it fades in.
  await vi.waitFor(() => expect(placeholder.hasAttribute("data-waiting")).toBe(false), { timeout: 3000 });
  // A second load waits again.
  await act(async () => root.render(<LoadingSwap loading={false} placeholder={<p id="skeleton">Loading</p>}><p>Rows</p></LoadingSwap>));
  act(() => root.render(<LoadingSwap loading placeholder={<p id="skeleton">Loading</p>}><p>Rows</p></LoadingSwap>));
  const next = [...container.querySelectorAll<HTMLElement>(".vx-loading-swap__placeholder")].at(-1)!;
  expect(next.hasAttribute("data-waiting")).toBe(true);
});

it("lets a placeholder whose answer came during its wait leave without taking height", async () => {
  appearance.reducedMotion = false;
  // Motion runs here, so the placeholder is still there on its way out.
  const swap = (loading: boolean) => <MotionConfig skipAnimations={false} reducedMotion="never">
    <LoadingSwap loading={loading} placeholder={<p id="skeleton">Loading</p>}><p>Rows</p></LoadingSwap></MotionConfig>;
  act(() => root.render(swap(true)));
  act(() => root.render(swap(false)));
  const left = container.querySelector<HTMLElement>(".vx-loading-swap__placeholder");
  expect(left).not.toBeNull();
  expect(left!.hasAttribute("data-waiting")).toBe(true);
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
