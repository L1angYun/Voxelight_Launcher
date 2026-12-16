// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { MotionConfig } from "motion/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Collapse } from "./Collapse";

const appearance = { effects: "full", reducedMotion: false };
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));

let root: Root, container: HTMLDivElement;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  Element.prototype.animate = vi.fn(() => ({ cancel() {} }) as unknown as Animation);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount()); container.remove(); vi.unstubAllGlobals();
  delete (Element.prototype as { animate?: unknown }).animate;
});

const render = (open: boolean) => act(async () => root.render(
  <MotionConfig skipAnimations={false} reducedMotion="never"><Collapse open={open}><button>Filter</button></Collapse></MotionConfig>,
));
const content = () => container.querySelector("button");

it("holds nothing while it is closed", async () => {
  await render(false);
  expect(content()).toBeNull();
  await render(true);
  expect(content()).not.toBeNull();
});

it("takes no input while it closes, and then is gone", async () => {
  await render(true);
  expect(content()!.closest("[inert]")).toBeNull();
  await render(false);
  expect(content()!.closest("[inert]")).not.toBeNull();
  await vi.waitFor(() => expect(content()).toBeNull());
});

it("opens again when the choice goes back half-way", async () => {
  await render(true);
  const button = content();
  await render(false);
  await render(true);
  expect(content()).toBe(button);
  expect(content()!.closest("[inert]")).toBeNull();
});

it("takes no room while closed in a column with a gap, the gap included", async () => {
  await act(async () => root.render(
    <div style={{ display: "flex", flexDirection: "column", rowGap: "16px" }}>
      <p>Above</p>
      <Collapse open={false}><button>Retry</button></Collapse>
    </div>,
  ));
  const outer = container.querySelector<HTMLElement>(".vx-collapse")!;
  expect(outer.style.marginBlockStart).toBe("-16px");
  await act(async () => root.render(
    <div style={{ display: "flex", flexDirection: "column", rowGap: "16px" }}>
      <p>Above</p>
      <Collapse open><button>Retry</button></Collapse>
    </div>,
  ));
  // Open, the content brings the gap back inside what the glide measures.
  expect(content()!.closest<HTMLElement>(".vx-collapse__body")!.style.paddingBlockStart).toBe("16px");
});
