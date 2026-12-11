// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ICON_TIP_DELAY_MS, iconTipLabel, mountIconTips } from "./iconTip";

let dispose: (() => void) | null = null;
let now = 0;

function iconButton(label: string, title = label) {
  const button = document.createElement("button");
  button.className = "vx-button vx-button--icon";
  button.setAttribute("aria-label", label);
  button.setAttribute("title", title);
  button.innerHTML = `<svg aria-hidden="true"></svg><span class="sr-only">${label}</span>`;
  document.body.append(button);
  return button;
}

function over(element: Element, related: Element | null = null) {
  element.dispatchEvent(new MouseEvent("pointerover", { bubbles: true, relatedTarget: related }));
}
function out(element: Element, related: Element | null = null) {
  element.dispatchEvent(new MouseEvent("pointerout", { bubbles: true, relatedTarget: related }));
}
const tip = () => document.querySelector<HTMLElement>(".vx-icon-tip")!;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  now = 0;
  vi.spyOn(performance, "now").mockImplementation(() => now);
  document.body.innerHTML = "";
  dispose = mountIconTips(document);
});

afterEach(() => {
  dispose?.();
  dispose = null;
  vi.useRealTimers();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("icon tips", () => {
  it("names an icon-only control after a short hover and hands its title back on leave", () => {
    const refresh = iconButton("Refresh");
    over(refresh);
    expect(tip().dataset.open).toBeUndefined();
    // The native title would show a second, slower tooltip.
    expect(refresh.hasAttribute("title")).toBe(false);
    vi.advanceTimersByTime(ICON_TIP_DELAY_MS);
    expect(tip().dataset.open).toBe("true");
    expect(tip().textContent).toBe("Refresh");
    expect(tip().getAttribute("aria-hidden")).toBe("true");
    out(refresh, document.body);
    expect(tip().dataset.open).toBe("false");
    expect(refresh.getAttribute("title")).toBe("Refresh");
  });

  it("shows the next neighbour at once while a tip has just been up", () => {
    const first = iconButton("Grid view"), second = iconButton("List view");
    over(first);
    vi.advanceTimersByTime(ICON_TIP_DELAY_MS);
    now = 100;
    out(first, second);
    over(second, first);
    expect(tip().dataset.open).toBe("true");
    expect(tip().textContent).toBe("List view");
    expect(tip().hasAttribute("data-instant")).toBe(true);
  });

  it("hides on press and stays hidden until the pointer leaves the pressed control", () => {
    const remove = iconButton("Remove");
    over(remove);
    vi.advanceTimersByTime(ICON_TIP_DELAY_MS);
    remove.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
    expect(tip().dataset.open).toBe("false");
    over(remove.querySelector("svg")!);
    vi.advanceTimersByTime(ICON_TIP_DELAY_MS * 2);
    expect(tip().dataset.open).toBe("false");
  });

  it("leaves controls with visible text, and opted-out areas alone", () => {
    const text = document.createElement("button");
    text.textContent = "Add server";
    text.setAttribute("aria-label", "Add a server");
    expect(iconTipLabel(text)).toBeNull();
    const hotbar = document.createElement("div");
    hotbar.setAttribute("data-no-tip", "");
    hotbar.append(iconButton("Slot 1"));
    expect(iconTipLabel(hotbar.firstElementChild!)).toBeNull();
    const option = document.createElement("button");
    option.setAttribute("role", "radio");
    option.innerHTML = `<svg></svg><span class="sr-only">Grid view</span>`;
    expect(iconTipLabel(option)).toBe("Grid view");
  });

  it("removes its element when disposed", () => {
    dispose?.();
    dispose = null;
    expect(document.querySelector(".vx-icon-tip")).toBeNull();
  });
});
