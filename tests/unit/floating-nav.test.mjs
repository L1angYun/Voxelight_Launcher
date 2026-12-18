import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { test, beforeEach, afterEach } from "node:test";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { JSDOM } from "jsdom";
import ts from "typescript";

// Run the real component and springs without a bundler or a WebGL context.
// Only external UI/provider boundaries are replaced; React and DOM effects run.
const projectRoot = resolve(import.meta.dirname, "../..");
const dom = new JSDOM("<!doctype html><html><body></body></html>");
for (const name of ["window", "document", "HTMLElement", "Element", "Event", "MouseEvent", "MutationObserver"]) {
  globalThis[name] = name === "window" ? dom.window : name === "document" ? dom.window.document : dom.window[name];
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let appearance;
let root;
let container;
let frames;
let frameId;
let now;
let observers;
let geometry;
let pointerCapture;
const pageIds = ["home", "library", "discover", "multiplayer", "settings", "downloads", "accounts"];

function loadSource(file, cache = new Map()) {
  if (cache.has(file)) return cache.get(file).exports;
  const module = { exports: {} };
  cache.set(file, module);
  const nativeRequire = createRequire(file);
  const require = (specifier) => {
    if (specifier.endsWith(".css")) return {};
    if (specifier === "react-i18next") return { useTranslation: () => ({ t: (key) => key }) };
    if (specifier.endsWith("/AppearanceProvider")) return { useAppearance: () => appearance };
    if (specifier.endsWith("/WindowChrome")) return { WindowChrome: ({ children, cluster }) => createElement("header", {}, children, cluster) };
    if (specifier.endsWith("/InstanceAnchor")) return { InstanceAnchor: () => null };
    if (specifier.endsWith("/PlayerAvatar")) return { PlayerAvatar: () => null };
    if (specifier.endsWith("/glass/GlassSystem")) {
      return { GlassSurface: ({ className, children }) => createElement("div", { className }, children) };
    }
    if (!specifier.startsWith(".")) return nativeRequire(specifier);
    const base = resolve(dirname(file), specifier);
    const source = [base, `${base}.ts`, `${base}.tsx`].find((candidate) => existsSync(candidate));
    assert.ok(source, `Cannot resolve ${specifier} from ${file}`);
    return loadSource(source, cache);
  };
  const output = ts.transpileModule(readFileSync(file, "utf8"), {
    fileName: file,
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  new Function("require", "module", "exports", output)(require, module, module.exports);
  return module.exports;
}

const { FloatingNav } = loadSource(resolve(projectRoot, "src/app/FloatingNav.tsx"));

test("navigation selection starts after one measurement frame", async () => {
  await render("home"); flush();
  await render("settings"); advance(2);
  const x = Number(slot().style.transform.match(/translate3d\(([-\d.]+)/)[1]);
  assert.ok(x > 0, "the selected lens must travel on the second RAF, after one measurement RAF");
});

test("the painted lens stays within the navigation when returning across its entire width", async () => {
  await render("settings"); flush();
  await render("home");
  for (let index = 0; index < 90; index++) {
    advance();
    const x = Number(slot().style.transform.match(/translate3d\(([-\d.]+)/)[1]);
    assert.ok(x >= 0 && x + Number.parseFloat(slot().style.width) <= geometry.navWidth, `lens escaped navigation at ${x}`);
  }
  assert.equal(nav().dataset.visualOwner, "lens");
});

test("low frame cadence advances navigation by elapsed time and reaches rest within five real seconds", async () => {
  for (const destination of ["library", "settings"]) {
    await render("home"); flush();
    await render(destination); advance();
    for (let index = 0; index < 5; index++) {
      act(() => {
        const pending = [...frames.values()]; frames.clear();
        now += 1000;
        for (const callback of pending) callback(now);
      });
    }
    assert.equal(nav().dataset.motionSettled, "true", `${destination}: 1Hz must not turn 5 seconds into 400ms of physics`);
    assert.equal(frames.size, 0, "the caught-up navigation must return to an idle scheduler");
  }
});

function rect(x, y, width, height) {
  return { x, y, left: x, top: y, width, height, right: x + width, bottom: y + height, toJSON() {} };
}

const originalBounds = dom.window.HTMLElement.prototype.getBoundingClientRect;
dom.window.HTMLElement.prototype.getBoundingClientRect = function () {
  if (this.classList.contains("vx-floating-nav")) return rect(200, 20, geometry.navWidth, 44);
  const page = this.dataset.page;
  if (page) {
    const item = geometry.items[page];
    return rect(200 + item.x, 20, item.width, 44);
  }
  return originalBounds.call(this);
};

beforeEach(() => {
  appearance = { effects: "full", reducedMotion: false };
  geometry = { navWidth: 850, items: Object.fromEntries(pageIds.map((page, index) => [page, { x: index * 100, width: 72 }])) };
  pointerCapture = { active: new Map(), set: 0, release: 0 };
  dom.window.HTMLElement.prototype.setPointerCapture = function (pointerId) {
    pointerCapture.active.set(this, pointerId);
    pointerCapture.set += 1;
  };
  dom.window.HTMLElement.prototype.hasPointerCapture = function (pointerId) {
    return pointerCapture.active.get(this) === pointerId;
  };
  dom.window.HTMLElement.prototype.releasePointerCapture = function (pointerId) {
    if (pointerCapture.active.get(this) !== pointerId) return;
    pointerCapture.active.delete(this);
    pointerCapture.release += 1;
  };
  frames = new Map();
  frameId = 0;
  now = 0;
  observers = new Set();
  globalThis.requestAnimationFrame = (callback) => { frames.set(++frameId, callback); return frameId; };
  globalThis.cancelAnimationFrame = (id) => frames.delete(id);
  globalThis.ResizeObserver = class {
    targets = new Set();
    constructor(callback) { this.callback = callback; observers.add(this); }
    observe(target) { this.targets.add(target); }
    unobserve(target) { this.targets.delete(target); }
    disconnect() { this.targets.clear(); observers.delete(this); }
  };
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  assert.equal(frames.size, 0, "unmount must cancel all pending animation/measurement frames");
  assert.equal(observers.size, 0, "unmount must disconnect all observers");
});

async function render(page = "settings", props = {}) {
  await act(async () => root.render(createElement(FloatingNav, {
    page, destination: page === "downloads" || page === "accounts" ? "library" : page,
    implemented: new Set(pageIds), onNavigate() {}, onSearch() {}, onOpenInstance() {}, ...props,
  })));
}

function advance(count = 1) {
  act(() => {
    for (let i = 0; i < count; i++) {
      const pending = [...frames.values()];
      frames.clear();
      now += 1000 / 60;
      for (const callback of pending) callback(now);
    }
  });
}

function flush() {
  for (let i = 0; frames.size && i < 400; i++) advance();
  assert.equal(frames.size, 0, "indicator should reach rest without a continuous frame loop");
}

function notify(element) {
  act(() => {
    for (const observer of observers) {
      if (observer.targets.has(element)) observer.callback([{ target: element, contentRect: element.getBoundingClientRect() }]);
    }
  });
}

function slot() { return container.querySelector(".vx-floating-nav__indicator-slot"); }
function nav() { return container.querySelector("nav"); }
function item(page) { return container.querySelector(`[data-page="${page}"]`); }

function dispatchPointer(type, clientX, target = nav(), pointerId = 1) {
  const event = new dom.window.MouseEvent(type, {
    bubbles: true,
    cancelable: true,
    button: 0,
    clientX,
    clientY: 28,
  });
  Object.defineProperties(event, {
    pointerId: { value: pointerId },
    pointerType: { value: "mouse" },
    isPrimary: { value: true },
  });
  act(() => target.dispatchEvent(event));
  return event;
}

test("repositions the indicator when full/lite/reduced-motion preferences change", async () => {
  await render();
  flush();
  assert.equal(slot().style.width, "72px");
  for (const next of [
    { effects: "lite", reducedMotion: false },
    { effects: "full", reducedMotion: false },
    { effects: "full", reducedMotion: true },
    { effects: "full", reducedMotion: false },
  ]) {
    appearance = next;
    await render();
    flush();
    assert.equal(slot().style.width, "72px");
    assert.equal(slot().style.transform, "translate3d(400px, 0px, 0)");
    assert.equal(slot().style.getPropertyValue("--jelly-matrix"), "");
    assert.equal(nav().dataset.motionSettled, "true");
  }
});

test("keeps one indicator node across navigation, hover, and static preference changes", async () => {
  await render("home");
  flush();
  const indicator = slot();
  await render("library");
  flush();
  assert.equal(slot(), indicator);
  act(() => item("settings").dispatchEvent(new dom.window.MouseEvent("pointerover", { bubbles: true })));
  await render("library", { activeTaskCount: 9 });
  appearance = { effects: "lite", reducedMotion: false };
  await render("library");
  flush();
  assert.equal(slot(), indicator);
});

for (const preference of ["reducedTransparency", "highContrast"]) {
  test(`keeps optical navigation static when ${preference} is requested`, async () => {
    await render("home");
    flush();
    appearance = { effects: "full", reducedMotion: false, [preference]: true };
    await render("settings");
    advance(4);
    assert.equal(slot().style.transform, "translate3d(400px, 0px, 0)");
    assert.equal(slot().style.getPropertyValue("--jelly-energy"), "");
    assert.equal(slot().style.getPropertyValue("--jelly-press"), "");
    flush();
    assert.equal(nav().dataset.motionSettled, "true");
  });
}

test("keeps one elastic capsule while dragging across the Settings divider", async () => {
  const navigations = [];
  await render("home", { onNavigate: (next) => navigations.push(next) });
  flush();
  const indicator = slot();
  dispatchPointer("pointerdown", 236, item("home"));
  dispatchPointer("pointermove", 636);
  advance(6);
  assert.equal(slot(), indicator);
  assert.equal(slot().dataset.activeId, "settings");
  assert.equal(item("settings").classList.contains("is-drag-target"), true);
  assert.ok(Number(slot().style.getPropertyValue("--jelly-press")) > 0);
  assert.ok(Number(slot().style.getPropertyValue("--jelly-energy")) > 0);
  assert.notEqual(slot().style.getPropertyValue("--jelly-bend-x"), "0px");
  const heldPressure = Number(slot().style.getPropertyValue("--jelly-press"));
  dispatchPointer("pointerup", 636);
  assert.deepEqual(navigations, ["settings"]);
  assert.equal(pointerCapture.active.size, 0);
  await render("settings", { onNavigate: (next) => navigations.push(next) });
  advance(4);
  const releasedPressure = Number(slot().style.getPropertyValue("--jelly-press"));
  assert.ok(releasedPressure > 0 && releasedPressure < heldPressure,
    "committing the selected page must let pressure spring back rather than snapping it away");
  flush();
  assert.equal(slot().style.getPropertyValue("--jelly-press"), "");
});

test("drags the active indicator with pointer capture and navigates once on release", async () => {
  const navigations = [];
  await render("home", { onNavigate: (next) => navigations.push(next) });
  flush();
  const indicator = slot();
  geometry.items.library.width = 104;
  notify(item("library"));

  dispatchPointer("pointerdown", 236, item("home"));
  assert.equal(nav().dataset.dragging, "true");
  dispatchPointer("pointermove", 336);
  assert.equal(item("library").classList.contains("is-drag-target"), true);
  advance(6);
  assert.equal(slot().dataset.activeId, "library");
  assert.equal(slot().dataset.dragging, "true");
  const width = Number.parseFloat(slot().style.width);
  assert.ok(width > 72 && width < 104, `expected width to glide from 72 toward 104, got ${width}`);
  assert.notEqual(slot().style.transform, "translate3d(0px, 0px, 0)");

  dispatchPointer("pointerup", 336);
  assert.deepEqual(navigations, ["library"]);
  assert.equal(nav().dataset.dragging, "false");
  assert.equal(pointerCapture.set, 1);
  assert.equal(pointerCapture.release, 1);
  assert.equal(pointerCapture.active.size, 0);

  act(() => item("home").dispatchEvent(new dom.window.MouseEvent("click", { bubbles: true, cancelable: true })));
  assert.deepEqual(navigations, ["library"], "the click synthesized after a drag must be ignored");
  assert.equal(slot(), indicator);
  await render("library", { onNavigate: (next) => navigations.push(next) });
  flush();
  assert.equal(slot().style.width, "104px");
});

test("cancels a dragged indicator without navigating", async () => {
  const navigations = [];
  await render("home", { onNavigate: (next) => navigations.push(next) });
  flush();
  dispatchPointer("pointerdown", 236, item("home"));
  dispatchPointer("pointermove", 536);
  dispatchPointer("pointercancel", 536);
  assert.deepEqual(navigations, []);
  assert.equal(nav().dataset.dragging, "false");
  assert.equal(pointerCapture.active.size, 0);
  flush();
  assert.equal(slot().style.transform, "translate3d(0px, 0px, 0)");
});

test("commits an unmoved captured press once so the current page can reset", async () => {
  const navigations = [];
  await render("home", { onNavigate: next => navigations.push(next) }); flush();
  dispatchPointer("pointerdown", 236, item("home"));
  dispatchPointer("pointerup", 236, nav());
  assert.deepEqual(navigations, ["home"], "captured pointerup must commit even when click is retargeted to nav");
  act(() => item("home").dispatchEvent(new dom.window.MouseEvent("click", { bubbles: true, cancelable: true })));
  assert.deepEqual(navigations, ["home"], "a subsequent synthesized button click must not commit a second reset");
});

test("an unmoved press released outside its original item does not navigate", async () => {
  const navigations = [];
  await render("home", { onNavigate: next => navigations.push(next) }); flush();
  dispatchPointer("pointerdown", 236, item("home"));
  dispatchPointer("pointerup", 350, nav());
  assert.deepEqual(navigations, []);
});

test("fades the retained lens on layers without moving it or scheduling motion", async () => {
  await render("library");
  flush();
  const position = slot().style.transform;
  await render("downloads", { activeTaskCount: 12 });
  assert.equal(slot().dataset.visible, "false");
  assert.equal(slot().style.transform, position);
  assert.equal(frames.size, 0);
  await render("library");
  assert.equal(slot().dataset.visible, "true");
  assert.equal(slot().style.transform, position);
});

test("follows active-item movement caused by sibling resizing without a nav resize", async () => {
  await render("library");
  flush();
  geometry.items.home.width = 100;
  geometry.items.library.x = 128;
  notify(item("home"));
  flush();
  assert.equal(slot().style.transform, "translate3d(128px, 0px, 0)");
  assert.equal(slot().style.getPropertyValue("--jelly-energy"), "");
});

test("keeps genuine navigation elastic and carries it on to a layout that changes on the way", async () => {
  await render("home");
  flush();
  await render("settings");
  advance(8);
  assert.ok(Number(slot().style.getPropertyValue("--jelly-energy")) > 0, "actual page navigation should stretch");
  geometry.navWidth = 900;
  geometry.items.settings.x = 450;
  const place = () => Number(/translate3d\(([-\d.]+)px/.exec(slot().style.transform)[1]);
  const before = place();
  notify(nav());
  advance(4);
  // A label that widens on the click is such a change: jumping to the end here
  // is what hid the slide.
  assert.ok(place() > before && place() < 440, `still travelling, at ${place()}`);
  flush();
  assert.equal(slot().style.transform, "translate3d(450px, 0px, 0)");
  assert.equal(slot().style.getPropertyValue("--jelly-energy"), "");
});

test("coalesces repeated layout notifications until the last geometry settles", async () => {
  await render();
  flush();
  for (const x of [410, 420, 430]) {
    geometry.navWidth += 10;
    geometry.items.settings.x = x;
    notify(nav());
    advance();
  }
  advance(4);
  assert.equal(slot().style.transform, "translate3d(430px, 0px, 0)");
  assert.equal(slot().style.getPropertyValue("--jelly-energy"), "");
  flush();
});

test("uses the current active page when animation frames are unavailable", async () => {
  const requestFrame = globalThis.requestAnimationFrame;
  const cancelFrame = globalThis.cancelAnimationFrame;
  delete globalThis.requestAnimationFrame;
  delete globalThis.cancelAnimationFrame;
  try {
    await render("home");
    await render("settings");
    assert.equal(slot().style.transform, "translate3d(400px, 0px, 0)");
  } finally {
    globalThis.requestAnimationFrame = requestFrame;
    globalThis.cancelAnimationFrame = cancelFrame;
  }
});
