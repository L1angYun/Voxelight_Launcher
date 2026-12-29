// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nextProvider } from "react-i18next";
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { isolatedStylesheetCss } from "../../test/isolatedStylesheetCss";
import { ProjectCard } from "./ProjectCard";
import type { FittableInstance } from "./versionFits";
import type { ResourceProject } from "../../lib/launcher";

const project: ResourceProject = { project_id: "project-fixture", slug: "project-fixture", title: "Fixture project",
  description: "A regular-weight description", icon_url: null, downloads: 1200,
  author: "Fixture author", project_type: "mod", versions: ["1.21.1"] };
let root: Root, container: HTMLDivElement, sheet: HTMLStyleElement;
const open = vi.fn(), install = vi.fn();

function dispatchPointer(
  target: EventTarget,
  type: "pointermove" | "pointerleave",
  init: { clientX?: number; clientY?: number; pointerType?: string } = {},
) {
  const PointerCtor = typeof PointerEvent !== "undefined" ? PointerEvent : MouseEvent;
  const event = new PointerCtor(type, {
    bubbles: true,
    clientX: init.clientX ?? 0,
    clientY: init.clientY ?? 0,
  });
  if (init.pointerType !== undefined) {
    Object.defineProperty(event, "pointerType", { value: init.pointerType });
  }
  target.dispatchEvent(event);
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  open.mockReset(); install.mockReset();
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  sheet = document.createElement("style");
  // A concrete inherited weight makes the selected parent override observable in jsdom.
  sheet.textContent = ".vx-project-card { font-weight: 400; }\n" + isolatedStylesheetCss(
    readFileSync("src/features/discover/discover.css", "utf8"), ["features", "overrides"]);
  document.head.append(sheet);
});
afterEach(() => { act(() => root.unmount()); container.remove(); sheet.remove(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it("moves the focus on to Details once the project is added", async () => {
  await render(false, project, undefined, undefined, [], { bound: true });
  const button = (name: string) => container.querySelector<HTMLButtonElement>(`.vx-project-card__${name}`)!;
  button("install").focus();
  await render(false, project, undefined, undefined, [], { bound: true, installing: true });
  button("install").blur();
  await render(false, project, undefined, undefined, [], { bound: true, added: true });
  expect(document.activeElement).toBe(button("details"));
});

async function render(
  selected: boolean,
  value: ResourceProject = project,
  gameVersion?: string,
  targetLoader?: string | null,
  instances: readonly FittableInstance[] = [],
  extra: { bound?: boolean; added?: boolean; installing?: boolean; landed?: boolean; filterSummary?: string; onShowSupport?: () => void } = {},
  language: "en-US" | "zh-CN" = "en-US",
) {
  const i18n = createLauncherI18n(language, language); await i18n.initPromise;
  await act(async () => root.render(<I18nextProvider i18n={i18n}><ProjectCard project={value} gameVersion={gameVersion} targetLoader={targetLoader}
    instances={instances} targetName="Fixture world" selected={selected} onOpen={open} onInstall={install} {...extra} /></I18nextProvider>));
}

/** Declarations of the discover.css rules (also inside @media) whose selector list contains `selector`. */
function ruleDeclarations(selector: string) {
  const found: CSSStyleDeclaration[] = [];
  const walk = (rules: CSSRuleList) => {
    for (const rule of Array.from(rules)) {
      if ("selectorText" in rule && (rule as CSSStyleRule).selectorText.split(",").map(part => part.trim()).includes(selector)) found.push((rule as CSSStyleRule).style);
      else if ("cssRules" in rule) walk((rule as CSSGroupingRule).cssRules);
    }
  };
  walk(sheet.sheet!.cssRules);
  expect(found, selector).toHaveLength(1);
  return found[0];
}

it("puts a check on the artwork of the project that was just installed", async () => {
  await render(false);
  expect(container.querySelector(".vx-project-card__landed")).toBeNull();
  await render(false, project, undefined, undefined, [], { landed: true });
  const check = container.querySelector(".vx-project-card__landed")!;
  expect(check.querySelector("svg")).not.toBeNull();
  // The toast says it; the mark is only the same news where the eye already is.
  expect(check.getAttribute("aria-hidden")).toBe("true");
});

it("exposes current project on its focusable Details control and preserves its direct dotted frame", async () => {
  await render(true);
  const article = container.querySelector("article")!;
  const details = container.querySelector<HTMLButtonElement>(".vx-project-card__actions .vx-button--ghost")!;
  expect(article.hasAttribute("aria-current")).toBe(false);
  expect(details.getAttribute("aria-current")).toBe("true");
  expect(details.disabled).toBe(false); details.focus(); expect(document.activeElement).toBe(details);
  expect(article.querySelector(":scope > .vx-lattice-frame")?.getAttribute("data-selected")).toBe("true");
  await act(async () => details.click()); expect(open).toHaveBeenCalledOnce(); expect(install).not.toHaveBeenCalled();
  await render(false);
  expect(details.hasAttribute("aria-current")).toBe(false);
  expect(article.querySelector(":scope > .vx-lattice-frame")?.getAttribute("data-selected")).toBe("false");
});

it("lights the card frame only when the card itself is focused, not a child control", async () => {
  await render(false);
  const article = container.querySelector<HTMLElement>("article")!;
  const details = container.querySelector<HTMLButtonElement>(".vx-project-card__details")!;
  const frame = () => article.querySelector(":scope > .vx-lattice-frame")!;
  expect(frame().getAttribute("data-focused")).toBe("false");
  await act(async () => details.focus());
  expect(document.activeElement).toBe(details);
  expect(frame().getAttribute("data-focused")).toBe("false");
  await act(async () => article.focus());
  expect(frame().getAttribute("data-focused")).toBe("true");
  await act(async () => details.focus());
  expect(frame().getAttribute("data-focused")).toBe("false");
});

it("does not add a selected background or inherited bold weight to the project card", async () => {
  await render(false);
  const card = container.querySelector<HTMLElement>("article")!;
  const original = { background: getComputedStyle(card).backgroundColor, weight: getComputedStyle(card).fontWeight };
  expect(original.background).not.toBe(""); expect(original.weight).toBe("400");
  await render(true);
  expect(getComputedStyle(card).backgroundColor).toBe(original.background);
  expect(getComputedStyle(card).fontWeight).toBe(original.weight);
});

it("opens the drawer from anywhere on the card through the stretched Details link", async () => {
  await render(false);
  const article = container.querySelector("article")!;
  const details = article.querySelector<HTMLButtonElement>(".vx-project-card__details")!;
  expect(details).not.toBeNull();
  // The Details button's ::after covers the whole card: the card is its containing block.
  const stretched = ruleDeclarations(".vx-project-card__details::after");
  expect(stretched.getPropertyValue("content")).toBe('""');
  expect(stretched.getPropertyValue("position")).toBe("absolute");
  expect(stretched.getPropertyValue("inset")).toMatch(/^0(px)?$/);
  expect(getComputedStyle(article).position).toBe("relative");
  expect(getComputedStyle(details).position).not.toBe("relative");
  const body = article.querySelector<HTMLElement>(".vx-project-card__body")!;
  await act(async () => body.dispatchEvent(new MouseEvent("click", { bubbles: true })));
  expect(open).toHaveBeenCalledOnce();
  expect(install).not.toHaveBeenCalled();
});

it("keeps the install action separate from the full-card details link", async () => {
  await render(false);
  const article = container.querySelector("article")!;
  const installButton = article.querySelector<HTMLButtonElement>(".vx-project-card__actions button:first-child")!;
  // Install is raised above the stretched ::after so it keeps its own clicks.
  expect(getComputedStyle(installButton).position).toBe("relative");
  expect(getComputedStyle(installButton).zIndex).toBe("1");
  // A pressed Details button must not transform: a transform would shrink the
  // ::after's containing block to the button while the pointer is down.
  expect(sheet.textContent).toMatch(/\.vx-project-card__details\.vx-button:active\s*\{\s*transform:\s*none;\s*\}/);
  await act(async () => installButton.click());
  expect(install).toHaveBeenCalledOnce();
  expect(open).not.toHaveBeenCalled();
});

it("opens supported versions from its own focusable control above the card's stretched Details link", async () => {
  const onShowSupport = vi.fn();
  const value = { ...project, versions: ["1.9", "1.20.1", "1.21.1", "1.20.1"], loaders: ["fabric"] };
  await render(false, value, "1.9", "fabric", [], { onShowSupport, filterSummary: "1.9 + Fabric" }, "zh-CN");
  const button = container.querySelector<HTMLButtonElement>('button[data-mod-support="card"]')!;
  expect(button).not.toBeNull();
  expect(button.type).toBe("button");
  expect(button.getAttribute("aria-haspopup")).toBe("dialog");
  expect(button.getAttribute("aria-label")).toBe("查看 Fixture project 支持的游戏版本");
  expect(button.title).toBe(button.getAttribute("aria-label"));
  expect(button.textContent).toContain("支持版本");
  expect(button.textContent).toContain("1.21.1、1.20.1…");
  expect(button.textContent).not.toContain("1.9");
  expect(document.getElementById(button.getAttribute("aria-describedby")!)?.textContent).toBe("1.21.1、1.20.1…");
  expect(container.querySelector(".vx-project-card__compatibility")?.textContent).toContain("1.9 + Fabric");
  expect(container.querySelector(".vx-project-card__actions")?.contains(button)).toBe(false);
  expect(button.tabIndex).toBe(0);
  await act(async () => button.focus());
  expect(document.activeElement).toBe(button);
  expect(onShowSupport).not.toHaveBeenCalled();
  const css = readFileSync("src/features/discover/projectSupportLink.css", "utf8");
  sheet.textContent += isolatedStylesheetCss(css, ["features"]);
  expect(getComputedStyle(button).position).toBe("relative");
  expect(getComputedStyle(button).zIndex).toBe("1");
  expect(getComputedStyle(button.closest(".vx-project-card__body")!).zIndex).toBe("1");
  expect(getComputedStyle(button).maxInlineSize).toBe("50%");
  expect(getComputedStyle(button.lastElementChild!).textOverflow).toBe("ellipsis");
  await act(async () => button.querySelector("span")!.click());
  expect(onShowSupport.mock.calls).toEqual([[]]);
  expect(open).not.toHaveBeenCalled();
  expect(install).not.toHaveBeenCalled();
});

it("keeps the support entry available without search metadata, even for an already added mod", async () => {
  const onShowSupport = vi.fn();
  const options = { onShowSupport, bound: true, added: true };
  await render(true, { ...project, versions: [] }, undefined, undefined, [], options, "zh-CN");
  const button = container.querySelector<HTMLButtonElement>('button[data-mod-support="card"]')!;
  expect(button).not.toBeNull();
  expect(button.textContent).toBe("支持版本");
  expect(button.hasAttribute("aria-describedby")).toBe(false);
  expect(button.disabled).toBe(false);
  await act(async () => button.click());
  expect(onShowSupport).toHaveBeenCalledOnce();
  expect(open).not.toHaveBeenCalled();
  expect(install).not.toHaveBeenCalled();
  await render(true, { ...project, versions: ["1.9", "1.10", "1.9"] }, undefined, undefined, [], options);
  expect(button.textContent).toContain("1.10, 1.9");
  expect(button.textContent).not.toContain("…");
});

it("only offers support for mods with a support handler", async () => {
  await render(false);
  expect(container.querySelector("[data-mod-support]")).toBeNull();
  for (const project_type of ["resourcepack", "shader", "modpack"] as const) {
    await render(false, { ...project, project_type }, undefined, undefined, [], { onShowSupport: vi.fn() });
    expect(container.querySelector("[data-mod-support]")).toBeNull();
  }
});

it("carries a passive glow layer without binding a pointer listener on the card", async () => {
  const treeAdd = vi.spyOn(EventTarget.prototype, "addEventListener");
  await render(false);
  const card = container.querySelector<HTMLElement>("article")!;
  const glow = card.querySelector<HTMLElement>(":scope > .vx-card-glow")!;
  expect(card.hasAttribute("data-card-glow-host")).toBe(true);
  expect(glow.getAttribute("aria-hidden")).toBe("true");
  expect(glow.dataset.active).toBe("false");
  const perCardCalls = treeAdd.mock.calls.filter((call, index) =>
    treeAdd.mock.contexts[index] === card
    && (call[0] === "pointermove" || call[0] === "pointerleave"));
  expect(perCardCalls).toHaveLength(0);
  treeAdd.mockRestore();
  await act(async () => {
    dispatchPointer(card, "pointermove", { clientX: 24, clientY: 18, pointerType: "mouse" });
  });
  expect(glow.dataset.active).toBe("false");
});

it("shows the target compatibility mark instead of every snapshot version", async () => {
  await render(false, { ...project, versions: ["1.21.1", "1.20.6", "1.20.1", "1.19.4"], loaders: ["fabric"] }, "1.21.1", "fabric");
  const card = container.querySelector<HTMLElement>("article")!;
  const badge = card.querySelector<HTMLElement>(".vx-project-card__compatibility")!;
  expect(badge.dataset.compatible).toBe("true");
  expect(badge.textContent).toBe("Fits Fixture world");
  expect(badge.querySelector(".vx-status-mark")?.getAttribute("data-state")).toBe("ok");
  expect(card.querySelector(".vx-project-card__versions")).toBeNull();
  expect(card.textContent).not.toContain("1.20.6");
  expect(card.querySelector(".vx-project-card__downloads .lucide-arrow-down-to-line")).not.toBeNull();
  expect(card.querySelector(".vx-project-card__details .lucide-info")).not.toBeNull();
});

it("states when the project has no version for the target", async () => {
  await render(false, { ...project, versions: ["1.20.6"] }, "1.21.1");
  const badge = container.querySelector<HTMLElement>(".vx-project-card__compatibility")!;
  expect(badge.dataset.compatible).toBe("false");
  expect(badge.textContent).toBe("No file for 1.21.1");
  expect(badge.querySelector(".vx-status-mark")?.getAttribute("data-state")).toBe("unknown");
});

it("keeps a Package tile behind a loading project icon, with the edge ring drawn above the icon", async () => {
  await render(false, { ...project, icon_url: "data:image/png;base64,fixture" });
  const art = container.querySelector<HTMLElement>(".vx-project-card__art")!;
  const img = art.querySelector("img")!;
  expect(art.querySelector("svg.lucide-package")).not.toBeNull();
  expect(img.getAttribute("src")).toBe("data:image/png;base64,fixture");
  expect(getComputedStyle(art).position).toBe("relative");
  expect(getComputedStyle(img).position).toBe("absolute");
  // The image covers the tile, so an inset ring on the tile itself would be hidden under it.
  expect(["", "none"]).toContain(getComputedStyle(art).boxShadow);
  for (const selector of [".vx-project-card__art::after", ".vx-project-details__art::after"]) {
    const ring = ruleDeclarations(selector);
    expect(ring.getPropertyValue("position")).toBe("absolute");
    expect(ring.getPropertyValue("inset")).toMatch(/^0(px)?$/);
    expect(ring.getPropertyValue("box-shadow")).toBe("inset 0 0 0 1px var(--border-subtle)");
    expect(ring.getPropertyValue("pointer-events")).toBe("none");
  }
});

it("hides the Package glyph once the icon has loaded and shows it again for a new or failed icon", async () => {
  await render(false, { ...project, icon_url: "https://cdn.example/sodium.png" });
  const art = container.querySelector<HTMLElement>(".vx-project-card__art")!;
  const glyph = art.querySelector<SVGElement>("svg.lucide-package")!;
  expect(art.hasAttribute("data-loaded")).toBe(false);
  expect(getComputedStyle(glyph).visibility).not.toBe("hidden");
  await act(async () => art.querySelector("img")!.dispatchEvent(new Event("load")));
  // A transparent icon must not show the glyph through it.
  expect(art.dataset.loaded).toBe("true");
  expect(getComputedStyle(glyph).visibility).toBe("hidden");

  await render(false, { ...project, icon_url: "https://cdn.example/lithium.png" });
  expect(art.hasAttribute("data-loaded")).toBe(false);
  expect(getComputedStyle(glyph).visibility).not.toBe("hidden");
  const next = art.querySelector("img")!;
  expect(next.getAttribute("src")).toBe("https://cdn.example/lithium.png");
  await act(async () => next.dispatchEvent(new Event("error")));
  expect(next.hidden).toBe(true);
  expect(art.hasAttribute("data-loaded")).toBe(false);
  expect(getComputedStyle(glyph).visibility).not.toBe("hidden");
});

it("leaves the hover fill to the card instead of a second pill on the stretched Details button", async () => {
  await render(false);
  const hover = ruleDeclarations(".vx-project-card__details.vx-button--ghost:hover");
  expect(hover.getPropertyValue("background")).toBe("transparent");
  expect(ruleDeclarations(".vx-project-card:not(.is-selected):hover").getPropertyValue("background")).toBe("var(--fill-hover)");
});

it("does not promise a fit for a mod on a target that cannot load mods", async () => {
  for (const loader of [null, "vanilla"]) {
    await render(false, project, "1.21.1", loader);
    const badge = container.querySelector<HTMLElement>(".vx-project-card__compatibility")!;
    expect(badge.dataset.compatible).toBe("false");
    expect(badge.textContent).toBe("Needs a mod loader");
    expect(badge.querySelector(".vx-status-mark")?.getAttribute("data-state")).toBe("warning");
  }
  // Resource packs fit a vanilla target by game version alone; a mod loader target keeps the success mark.
  await render(false, { ...project, project_type: "resourcepack" }, "1.21.1", null);
  expect(container.querySelector(".vx-project-card__compatibility")?.textContent).toBe("Fits Fixture world");
  await render(false, { ...project, loaders: ["fabric"] }, "1.21.1", "fabric");
  const badge = container.querySelector<HTMLElement>(".vx-project-card__compatibility")!;
  expect(badge.dataset.compatible).toBe("true");
  expect(badge.querySelector(".vx-status-mark")?.getAttribute("data-state")).toBe("ok");
});

it("lists the local instances that fit in the compatibility tooltip", async () => {
  const instances: FittableInstance[] = [
    { id: "alpha", name: "Alpha", versionId: "1.21.1-fabric", gameVersion: "1.21.1", loader: "fabric" },
    { id: "beta", name: "Beta", versionId: "1.21.1-fabric-2", gameVersion: "1.21.1", loader: "fabric" },
    { id: "forge", name: "Forge", versionId: "1.21.1-forge", gameVersion: "1.21.1", loader: "forge" },
  ];
  await render(false, { ...project, loaders: ["fabric"] }, "1.21.1", "fabric", instances);
  const badge = container.querySelector<HTMLElement>(".vx-project-card__compatibility")!;
  expect(badge.textContent).toBe("Fits Fixture world");
  expect(badge.title).toBe("Alpha, Beta");

  await render(false, { ...project, project_type: "modpack", loaders: ["fabric"] }, "1.21.1", "fabric", instances);
  expect(container.querySelector(".vx-project-card__compatibility")).toBeNull();

  await render(false, { ...project, loaders: ["fabric"] }, "1.21.1", "fabric", []);
  expect(container.querySelector<HTMLElement>(".vx-project-card__compatibility")?.title).toBe("Fits Fixture world");
});

it("shows no target compatibility on a modpack, which installs as a new instance", async () => {
  const modpack: ResourceProject = { ...project, project_type: "modpack", title: "Fixture pack", versions: ["1.20.1"] };
  const fitting: FittableInstance = { id: "a", name: "World A", versionId: "1.20.1", gameVersion: "1.20.1", loader: null } as FittableInstance;
  await render(false, modpack, "1.21.1", "fabric", [fitting]);
  expect(container.querySelector(".vx-project-card__compatibility")).toBeNull();
  const install = Array.from(container.querySelectorAll("button")).find(button => button.textContent === "New instance")!;
  expect(install.getAttribute("aria-label")).toBe("Create a new instance for Fixture pack");
});

it("offers Add and Added in bound mode and keeps the inline progress inside the action column", async () => {
  await render(false, project, "1.21.1", "fabric", [], { bound: true });
  const add = container.querySelector<HTMLButtonElement>(".vx-project-card__install")!;
  expect(add.textContent).toBe("Add");
  expect(add.getAttribute("aria-label")).toBe("Add Fixture project to Fixture world");
  expect(add.classList.contains("vx-button--ghost")).toBe(true);

  await render(false, project, "1.21.1", "fabric", [], { bound: true, added: true });
  const added = container.querySelector<HTMLButtonElement>(".vx-project-card__install")!;
  expect(added.textContent).toBe("Added");
  expect(added.disabled).toBe(true);
  expect(added.querySelector(".lucide-check")).not.toBeNull();

  await render(false, project, "1.21.1", "fabric", [], { bound: true, installing: true });
  const installing = container.querySelector<HTMLElement>(".vx-project-card__action-stack > .vx-lattice-progress-host")!;
  expect(installing).not.toBeNull();
  // The slot is one thin row: only the bar draws there, the dot field has no room.
  expect(installing.hasAttribute("data-compact")).toBe(true);
  expect(installing.querySelector(".vx-lattice-progress__fill")).not.toBeNull();
});
