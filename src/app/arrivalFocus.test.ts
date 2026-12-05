// SPDX-License-Identifier: GPL-3.0-only
// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { arrivalFocusIsOwnedByOverlay, focusPageArrival } from "./arrivalFocus";

function stageWithTitle(): { stage: HTMLElement; title: HTMLElement } {
  const main = document.createElement("main");
  const stage = document.createElement("div");
  stage.className = "vx-page-stage";
  const title = document.createElement("h1");
  title.textContent = "Library";
  stage.append(title);
  main.append(stage);
  document.body.append(main);
  return { stage, title };
}

afterEach(() => {
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

describe("page arrival focus", () => {
  it("focuses the new page's h1 and makes it programmatically focusable", () => {
    const { stage, title } = stageWithTitle();
    focusPageArrival(stage, null);
    expect(title.getAttribute("tabindex")).toBe("-1");
    expect(document.activeElement).toBe(title);
  });

  it("does not steal focus from an open anchored popup", () => {
    const { stage, title } = stageWithTitle();
    const popup = document.createElement("div");
    popup.className = "vx-anchored-popup";
    popup.dataset.present = "true";
    const option = document.createElement("button");
    option.textContent = "Fabric";
    popup.append(option);
    document.body.append(popup);
    option.focus();

    focusPageArrival(stage, null);

    expect(document.activeElement).toBe(option);
    expect(title.hasAttribute("tabindex")).toBe(false);
  });

  it("does not steal focus from an open native popover", () => {
    const { stage } = stageWithTitle();
    const popover = document.createElement("div");
    popover.setAttribute("popover", "manual");
    const action = document.createElement("button");
    popover.append(action);
    document.body.append(popover);
    action.focus();
    const nativeMatches = popover.matches.bind(popover);
    vi.spyOn(popover, "matches").mockImplementation((selector: string) => selector === ":popover-open" || nativeMatches(selector));

    focusPageArrival(stage, null);

    expect(document.activeElement).toBe(action);
  });

  it("still restores the opener when no popover owns focus", () => {
    const { stage } = stageWithTitle();
    const opener = document.createElement("button");
    document.body.append(opener);
    opener.focus();

    focusPageArrival(stage, opener);

    expect(document.activeElement).toBe(opener);
    expect(stage.querySelector("h1")?.hasAttribute("tabindex")).toBe(false);
  });

  it("reports the overlay for an element inside an anchored popup", () => {
    expect(arrivalFocusIsOwnedByOverlay(null)).toBe(false);
    expect(arrivalFocusIsOwnedByOverlay(document.body)).toBe(false);
    const popup = document.createElement("div");
    popup.className = "vx-anchored-popup";
    const child = document.createElement("button");
    popup.append(child);
    document.body.append(popup);
    expect(arrivalFocusIsOwnedByOverlay(child)).toBe(true);
  });
});
