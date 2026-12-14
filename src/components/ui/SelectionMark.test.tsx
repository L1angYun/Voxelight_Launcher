// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SelectionGroup, SelectionMark, SelectionProjectionContext } from "./SelectionMark";

const appearance = { effects: "full", reducedMotion: false };
vi.mock("../../app/AppearanceProvider", () => ({ useAppearance: () => appearance }));

let root: Root, container: HTMLDivElement;
let progress: number | null;
let hidden = false;
const animate = vi.fn(() => ({ cancel: vi.fn(), effect: { getComputedTiming: () => ({ progress }) } }));
const originalLeft = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetLeft")!;
const originalWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetWidth")!;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  appearance.effects = "full";
  progress = 1;
  animate.mockClear();
  Object.defineProperty(HTMLElement.prototype, "animate", { configurable: true, value: animate });
  Object.defineProperty(HTMLElement.prototype, "offsetLeft", { configurable: true, get() { return hidden ? 0 : Number(this.dataset.x ?? 0); } });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, get() { return hidden ? 0 : Number(this.dataset.w ?? 0); } });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount()); container.remove();
  Reflect.deleteProperty(HTMLElement.prototype, "animate");
  Object.defineProperty(HTMLElement.prototype, "offsetLeft", originalLeft);
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", originalWidth);
  vi.unstubAllGlobals();
});

const places = [["one", 0, 50], ["two", 100, 70], ["three", 200, 60]] as const;
const select = (selected: string) => act(async () => root.render(
  <SelectionProjectionContext.Provider value={false}>
    <SelectionGroup>
      {places.map(([id, x, w]) => (
        <button key={id} data-x={x} data-w={w}>{id === selected ? <SelectionMark location={id} /> : null}</button>
      ))}
    </SelectionGroup>
  </SelectionProjectionContext.Provider>,
));
const firstFrame = () => (animate.mock.lastCall as unknown as [Keyframe[]])[0][0];

it("glides from the item it leaves, measured inside its own group", async () => {
  await select("one");
  expect(animate).not.toHaveBeenCalled();
  await select("two");
  expect(animate).toHaveBeenCalledOnce();
  expect(firstFrame()).toEqual({ translate: "-100px 0px", width: "50px", height: "0px" });
});

it("finds the place it leaves when its dialog was still closed at the first look", async () => {
  hidden = true;
  await select("one");
  hidden = false;
  await select("two");
  expect(firstFrame()).toEqual({ translate: "-100px 0px", width: "50px", height: "0px" });
});

it("goes on from where it is when the choice changes half-way", async () => {
  await select("one");
  await select("two");
  progress = .5;
  await select("three");
  expect(firstFrame()).toEqual({ translate: "-150px 0px", width: "60px", height: "0px" });
});

it("stays put when the same item is drawn again", async () => {
  await select("one");
  await select("one");
  expect(animate).not.toHaveBeenCalled();
});

it("changes at once in Lite", async () => {
  appearance.effects = "lite";
  await select("one");
  await select("two");
  expect(animate).not.toHaveBeenCalled();
});
