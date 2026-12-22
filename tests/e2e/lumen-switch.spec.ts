// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

type Region = { old: number; new: number };
interface SwitchFrame {
  t: number;
  status: Region;
  transcript: Region;
  composer: Region;
  oldField: number;
  newField: number;
  oldTx: number;
  newTx: number;
  oldInert: boolean;
  oldAriaHidden: boolean;
  oldPointerEvents: string;
  pendingInteractive: boolean;
}
interface SwitchTrace {
  clickedAt: number;
  frames: SwitchFrame[];
  animations: LayerAnimation[];
}
interface LayerAnimation {
  target: "old" | "new";
  from: string;
  to: string;
  fromOpacity: number;
  toOpacity: number;
  duration: number;
  easing: string;
  createdAt: number;
}

async function openLumen(page: Page, effects: "full" | "lite" = "full") {
  await page.setViewportSize({ width: 1130, height: 740 });
  await installLauncherFixture(page, {
    language: "en-US",
    effects,
    assistant: { model: "gpt-4o-mini", baseUrl: "http://127.0.0.1:11434/v1" },
  });
  await page.addInitScript(() => {
    const api = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
    }).__TAURI_INTERNALS__;
    const original = api.invoke;
    api.invoke = async (name, args) => {
      const data = await original(name, args);
      if (name === "assistant_chat" && data) {
        const prompt = (args?.request as { prompt?: string } | undefined)?.prompt ?? "";
        const paragraphs = Array.from({ length: 12 }, (_, index) =>
          `Paragraph ${index + 1}: ${prompt} stays readable.`).join("\n\n");
        (data as { reply: string }).reply = `${prompt}\n\n${paragraphs}`;
      }
      return data;
    };
  });
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
  await page.keyboard.press("Control+Shift+K");
  await expect(page.getByRole("dialog", { name: "Lumen" })).toBeVisible();
}

function describeRelative(frames: SwitchFrame[], clickedAt: number, region?: keyof SwitchFrame) {
  return frames.slice(0, 10).map((frame) => {
    const values = region && region !== "t" && typeof frame[region] === "object"
      ? `${region} old=${(frame[region] as Region).old.toFixed(3)} new=${(frame[region] as Region).new.toFixed(3)}`
      : `status old=${frame.status.old.toFixed(3)} new=${frame.status.new.toFixed(3)} `
        + `composer old=${frame.composer.old.toFixed(3)} new=${frame.composer.new.toFixed(3)} `
        + `field old=${frame.oldField.toFixed(3)} new=${frame.newField.toFixed(3)} `
        + `tx old=${frame.oldTx.toFixed(1)} new=${frame.newTx.toFixed(1)}`;
    return `+${(frame.t - clickedAt).toFixed(0)}ms ${values}`;
  }).join("\n");
}

/** Record effective opacity and horizontal offset of both conversation layers on every animation frame. */
async function sampleSwitch(page: Page, tabIndex: number): Promise<SwitchTrace> {
  return page.evaluate((index) => new Promise<SwitchTrace>((resolve, reject) => {
    const dialog = document.querySelector<HTMLDialogElement>("dialog.vx-assistant-dialog");
    if (!dialog) {
      reject(new Error("Missing assistant dialog"));
      return;
    }
    const slots = Array.from(dialog.querySelectorAll<HTMLElement>(".vx-threads__slot"));
    const tabs = Array.from(dialog.querySelectorAll<HTMLButtonElement>(".vx-threads__tab"));
    const oldSlot = slots.find((slot) => !slot.hasAttribute("inert"));
    const newSlot = slots[index];
    const tab = tabs[index];
    if (!oldSlot || !newSlot || !tab) {
      reject(new Error("Missing conversation slots or tabs"));
      return;
    }
    const outgoingSlot = oldSlot;
    const readOpacity = (target: Element | null) => {
      if (!target) return 0;
      let value = 1;
      for (let node: Element | null = target; node; node = node.parentElement) {
        const style = getComputedStyle(node);
        if (style.display === "none" || style.visibility === "hidden") return 0;
        const opacity = Number.parseFloat(style.opacity);
        value *= Number.isFinite(opacity) ? opacity : 1;
      }
      return value;
    };
    const readTranslateX = (target: Element | null) => {
      if (!target) return 0;
      const transform = getComputedStyle(target).transform;
      if (!transform || transform === "none") return 0;
      const match = /^matrix(3d)?\((.+)\)$/.exec(transform);
      if (!match) return 0;
      const values = match[2].split(",").map(Number);
      return match[1] ? values[12] : values[4];
    };
    const parts = (slot: Element) => ({
      status: slot.querySelector(".vx-assistant-status"),
      transcript: slot.querySelector(".vx-assistant-transcript"),
      composer: slot.querySelector(".vx-assistant-composer textarea"),
      field: slot.querySelector(".vx-assistant-composer__field"),
      pane: slot.querySelector(".vx-threads__pane"),
    });
    const before = parts(oldSlot);
    const after = parts(newSlot);
    const outgoingShell = oldSlot.querySelector<HTMLElement>(".vx-assistant-shell");
    const animations: LayerAnimation[] = [];
    const originalAnimate = Element.prototype.animate;
    Element.prototype.animate = function (keyframes, options) {
      const createdAt = performance.now();
      const animation = originalAnimate.call(this, keyframes, options);
      if (this === before.pane || this === after.pane) {
        const list = Array.isArray(keyframes) ? keyframes : [keyframes];
        const first = list[0] as Keyframe | undefined;
        const last = list[list.length - 1] as Keyframe | undefined;
        animations.push({
          target: this === before.pane ? "old" : "new",
          from: typeof first?.transform === "string" ? first.transform : "",
          to: typeof last?.transform === "string" ? last.transform : "",
          fromOpacity: Number(first?.opacity ?? 1),
          toOpacity: Number(last?.opacity ?? 1),
          duration: typeof options === "number" ? options : Number(options?.duration ?? 0),
          easing: typeof options === "number" ? "" : String(options?.easing ?? ""),
          createdAt,
        });
      }
      return animation;
    };
    const frames: SwitchFrame[] = [];
    const clickedAt = performance.now();
    function tick(now: number) {
      const oldOpacity = readOpacity(before.status);
      const newOpacity = readOpacity(after.status);
      frames.push({
        t: now,
        status: { old: oldOpacity, new: newOpacity },
        transcript: { old: readOpacity(before.transcript), new: readOpacity(after.transcript) },
        composer: { old: readOpacity(before.composer), new: readOpacity(after.composer) },
        oldField: readOpacity(before.field),
        newField: readOpacity(after.field),
        oldTx: readTranslateX(before.pane),
        newTx: readTranslateX(after.pane),
        oldInert: outgoingSlot.hasAttribute("inert"),
        oldAriaHidden: outgoingSlot.getAttribute("aria-hidden") === "true",
        pendingInteractive: newSlot.getAttribute("data-switch") === "pending" && getComputedStyle(after.pane!).pointerEvents !== "none",
        oldPointerEvents: outgoingShell ? getComputedStyle(outgoingShell).pointerEvents : "",
      });
      const settled = oldOpacity <= 0.001 && newOpacity >= 0.999
        && Math.abs(readTranslateX(before.pane)) < 0.05 && Math.abs(readTranslateX(after.pane)) < 0.05;
      if (now - clickedAt < 4000 && !(now - clickedAt >= 260 && settled)) requestAnimationFrame(tick);
      else {
        Element.prototype.animate = originalAnimate;
        resolve({ clickedAt, frames, animations });
      }
    }
    requestAnimationFrame(tick);
    tab.click();
  }), tabIndex);
}

async function waitForSwitchSettle(page: Page) {
  await expect.poll(() => page.evaluate(() => {
    const dialog = document.querySelector<HTMLDialogElement>("dialog.vx-assistant-dialog");
    if (!dialog) return false;
    const readOpacity = (target: Element | null) => {
      if (!target) return 0;
      let value = 1;
      for (let node: Element | null = target; node; node = node.parentElement) {
        const style = getComputedStyle(node);
        if (style.display === "none" || style.visibility === "hidden") return 0;
        const opacity = Number.parseFloat(style.opacity);
        value *= Number.isFinite(opacity) ? opacity : 1;
      }
      return value;
    };
    const readTranslateX = (target: Element | null) => {
      if (!target) return 0;
      const transform = getComputedStyle(target).transform;
      if (!transform || transform === "none") return 0;
      const match = /^matrix(3d)?\((.+)\)$/.exec(transform);
      if (!match) return 0;
      const values = match[2].split(",").map(Number);
      return match[1] ? values[12] : values[4];
    };
    const slots = Array.from(dialog.querySelectorAll<HTMLElement>(".vx-threads__slot"));
    const active = slots.find((slot) => !slot.hasAttribute("inert"));
    if (!active) return false;
    const pane = active.querySelector(".vx-threads__pane");
    const field = active.querySelector(".vx-assistant-composer__field");
    const composer = active.querySelector(".vx-assistant-composer textarea");
    if (!pane || !field || !composer) return false;
    const inactiveHidden = slots.filter((slot) => slot !== active).every((slot) =>
      readOpacity(slot.querySelector(".vx-threads__pane")) <= 0.001
      && readOpacity(slot.querySelector(".vx-assistant-composer textarea")) <= 0.001);
    const running = dialog.getAnimations({ subtree: true }).filter((animation) =>
      animation.playState === "running"
      && Number.isFinite(animation.effect?.getComputedTiming().endTime ?? Number.POSITIVE_INFINITY)
      && !(animation instanceof CSSAnimation && animation.animationName === "vx-lumen-ripple")).length;
    return readOpacity(pane) > 0.99 && readOpacity(composer) > 0.99 && readOpacity(field) > 0.99
      && Math.abs(readTranslateX(pane)) < 0.2 && inactiveHidden && running === 0;
  }), { timeout: 5000 }).toBe(true);
}

function assertSwitchTrace(trace: SwitchTrace, direction: "left" | "right") {
  const moved = trace.frames.filter((frame) => frame.t >= trace.clickedAt - 1);
  expect(moved.length).toBeGreaterThan(0);
  for (const region of ["status", "transcript", "composer"] as const) {
    const overlap = moved.filter((frame) => frame[region].old > 0.35 && frame[region].new > 0.35);
    expect(overlap, `${direction} ${region} overlap:\n${describeRelative(overlap, trace.clickedAt, region)}`).toEqual([]);
    const ordered = moved.filter((frame) => frame[region].new > 0.35 && frame[region].old > 0.1);
    expect(ordered, `${direction} ${region} order:\n${describeRelative(ordered, trace.clickedAt, region)}`).toEqual([]);
  }
  const fieldDrop = moved.filter((frame) => Math.max(frame.oldField, frame.newField) < 0.95);
  expect(fieldDrop, `${direction} composer field flashed:\n${describeRelative(fieldDrop, trace.clickedAt)}`).toEqual([]);
  expect(moved.every((frame) => frame.oldInert && frame.oldAriaHidden),
    `${direction} outgoing layer stayed interactive or announced`).toBe(true);
  expect(moved.some((frame) => frame.pendingInteractive)).toBe(false);
  expect(moved.every((frame) => frame.oldPointerEvents === "none"),
    `${direction} outgoing layer accepted pointer input`).toBe(true);

  const outLayer = trace.animations.find((item) => item.target === "old");
  const inLayer = trace.animations.find((item) => item.target === "new");
  expect(outLayer, `${direction} outgoing animation`).toBeTruthy();
  expect(inLayer, `${direction} incoming animation`).toBeTruthy();
  if (outLayer && inLayer) {
    expect(outLayer.duration + inLayer.duration, `${direction} duration`).toBeLessThanOrEqual(260);
    expect(outLayer.toOpacity, `${direction} outgoing opacity`).toBeLessThanOrEqual(0.01);
    expect(inLayer.fromOpacity, `${direction} incoming opacity`).toBeLessThanOrEqual(0.01);
    expect(inLayer.toOpacity, `${direction} incoming opacity`).toBeGreaterThanOrEqual(0.99);
    expect(inLayer.createdAt - outLayer.createdAt, `${direction} sequential phases`)
      .toBeGreaterThanOrEqual(outLayer.duration - 2);
    const x = (transform: string) => {
      const match = /translateX\((-?[\d.]+)px\)/.exec(transform);
      return match ? Number(match[1]) : Number.NaN;
    };
    const outFrom = x(outLayer.from);
    const outTo = x(outLayer.to);
    const inFrom = x(inLayer.from);
    const inTo = x(inLayer.to);
    expect(Math.abs(outFrom)).toBeLessThan(0.01);
    expect(Math.abs(inTo)).toBeLessThan(0.01);
    expect(Math.abs(outTo - outFrom), `${direction} outgoing distance`).toBeGreaterThanOrEqual(12);
    expect(Math.abs(outTo - outFrom), `${direction} outgoing distance`).toBeLessThanOrEqual(16);
    expect(Math.abs(inTo - inFrom), `${direction} incoming distance`).toBeGreaterThanOrEqual(12);
    expect(Math.abs(inTo - inFrom), `${direction} incoming distance`).toBeLessThanOrEqual(16);
    if (direction === "right") {
      expect(outTo, "outgoing should move left").toBeLessThan(-11);
      expect(inFrom, "incoming should arrive from the right").toBeGreaterThan(11);
    } else {
      expect(outTo, "outgoing should move right").toBeGreaterThan(11);
      expect(inFrom, "incoming should arrive from the left").toBeLessThan(-11);
    }
  }

  const maxAbs = Math.max(...moved.map((frame) => Math.max(Math.abs(frame.oldTx), Math.abs(frame.newTx))));
  expect(maxAbs, `${direction} slide distance`).toBeLessThanOrEqual(16.5);
}

async function switchAfterMidFlight(page: Page, from: number, to: number, phase: "out" | "in") {
  await page.evaluate(({ fromIndex, toIndex, watch }) => new Promise<void>((resolve) => {
    const dialog = document.querySelector<HTMLDialogElement>("dialog.vx-assistant-dialog")!;
    const tabs = Array.from(dialog.querySelectorAll<HTMLButtonElement>(".vx-threads__tab"));
    const slots = Array.from(dialog.querySelectorAll<HTMLElement>(".vx-threads__slot"));
    const readOpacity = (target: Element | null) => {
      if (!target) return 0;
      let value = 1;
      for (let node: Element | null = target; node; node = node.parentElement) {
        const style = getComputedStyle(node);
        if (style.display === "none" || style.visibility === "hidden") return 0;
        const opacity = Number.parseFloat(style.opacity);
        value *= Number.isFinite(opacity) ? opacity : 1;
      }
      return value;
    };
    const started = performance.now();
    tabs[toIndex].click();
    function check(now: number) {
      const value = watch === "out"
        ? readOpacity(slots[fromIndex].querySelector(".vx-threads__pane"))
        : readOpacity(slots[toIndex].querySelector(".vx-threads__pane"));
      const hit = watch === "out" ? value > 0.05 && value < 0.7 : value > 0.15 && value < 0.9;
      if (hit || now - started > 2000) {
        tabs[fromIndex].click();
        resolve();
        return;
      }
      requestAnimationFrame(check);
    }
    requestAnimationFrame(check);
  }), { fromIndex: from, toIndex: to, watch: phase });
}

test("Lumen switches conversations in one beat with no stacked text", async ({ page }) => {
  await openLumen(page);
  const dialog = page.locator("dialog.vx-assistant-dialog");
  const tabs = dialog.getByRole("tab");
  const add = dialog.getByRole("button", { name: "New conversation", exact: true });
  await add.click();
  await add.click();
  await expect(tabs).toHaveCount(3);
  await waitForSwitchSettle(page);
  const activeField = () => dialog.locator(".vx-threads__slot:not([inert]) textarea");
  await activeField().fill("Third draft");
  await tabs.nth(0).click();
  await waitForSwitchSettle(page);
  await activeField().fill("First draft");
  await tabs.nth(1).click();
  await waitForSwitchSettle(page);
  await activeField().fill("Second draft");
  await tabs.nth(0).click();
  await waitForSwitchSettle(page);

  const right = await sampleSwitch(page, 1);
  await waitForSwitchSettle(page);
  assertSwitchTrace(right, "right");
  const left = await sampleSwitch(page, 0);
  await waitForSwitchSettle(page);
  assertSwitchTrace(left, "left");

  const drafts = await page.evaluate(() =>
    Array.from(document.querySelectorAll<HTMLTextAreaElement>(".vx-threads__slot textarea"), (field) => field.value));
  expect(drafts).toEqual(["First draft", "Second draft", "Third draft"]);
});

test("Lumen reverses a conversation switch cleanly and keeps drafts and scroll", async ({ page }) => {
  await openLumen(page);
  const dialog = page.locator("dialog.vx-assistant-dialog");
  const tabs = dialog.getByRole("tab");
  const add = dialog.getByRole("button", { name: "New conversation", exact: true });
  await add.click();
  await add.click();
  await expect(tabs).toHaveCount(3);
  await waitForSwitchSettle(page);
  const active = () => dialog.locator(".vx-threads__slot:not([inert])");
  await active().locator("textarea").fill("Third draft");
  await tabs.nth(0).click();
  await waitForSwitchSettle(page);
  await active().locator("textarea").fill("First draft");
  await tabs.nth(1).click();
  await waitForSwitchSettle(page);
  await active().locator("textarea").fill("Second message");
  await active().locator("textarea").press("Enter");
  await expect(active().locator(".vx-assistant-transcript")).toContainText("Paragraph 12");
  const transcript = active().locator(".vx-assistant-transcript");
  const scrollable = await transcript.evaluate((node) => node.scrollHeight - node.clientHeight);
  expect(scrollable).toBeGreaterThan(80);
  await transcript.evaluate((node) => {
    node.scrollTop = 36;
    node.dispatchEvent(new Event("scroll"));
  });
  await expect.poll(() => transcript.evaluate((node) => node.scrollTop)).toBe(36);
  await active().locator("textarea").fill("Second draft");
  await tabs.nth(0).click();
  await waitForSwitchSettle(page);

  await switchAfterMidFlight(page, 0, 1, "out");
  await waitForSwitchSettle(page);
  await expect(active().locator("textarea")).toHaveValue("First draft");
  let drafts = await page.evaluate(() =>
    Array.from(document.querySelectorAll<HTMLTextAreaElement>(".vx-threads__slot textarea"), (field) => field.value));
  expect(drafts).toEqual(["First draft", "Second draft", "Third draft"]);

  await switchAfterMidFlight(page, 0, 2, "in");
  await waitForSwitchSettle(page);
  await expect(active().locator("textarea")).toHaveValue("First draft");
  drafts = await page.evaluate(() =>
    Array.from(document.querySelectorAll<HTMLTextAreaElement>(".vx-threads__slot textarea"), (field) => field.value));
  expect(drafts).toEqual(["First draft", "Second draft", "Third draft"]);
  const leftovers = await page.evaluate(() => {
    const dialog = document.querySelector<HTMLDialogElement>("dialog.vx-assistant-dialog")!;
    const slots = Array.from(dialog.querySelectorAll<HTMLElement>(".vx-threads__slot"));
    const active = slots.find((slot) => !slot.hasAttribute("inert"))!;
    return slots.filter((slot) => slot !== active).map((slot) => {
      const pane = slot.querySelector(".vx-threads__pane")!;
      const style = getComputedStyle(pane);
      return { opacity: Number.parseFloat(style.opacity), visibility: style.visibility, inert: slot.hasAttribute("inert") };
    });
  });
  expect(leftovers.every((item) => item.opacity <= 0.001 && item.inert)).toBe(true);

  await tabs.nth(1).click();
  await waitForSwitchSettle(page);
  await expect.poll(() => active().locator(".vx-assistant-transcript").evaluate((node) => node.scrollTop)).toBe(36);

  for (const index of [2, 0, 2, 1, 0]) {
    await page.evaluate((target) => {
      document.querySelectorAll<HTMLButtonElement>(".vx-threads__tab")[target].click();
    }, index);
    await page.waitForTimeout(25);
  }
  await waitForSwitchSettle(page);
  await expect(active().locator("textarea")).toHaveValue("First draft");
  drafts = await page.evaluate(() =>
    Array.from(document.querySelectorAll<HTMLTextAreaElement>(".vx-threads__slot textarea"), (field) => field.value));
  expect(drafts).toEqual(["First draft", "Second draft", "Third draft"]);
  const rapidLeftovers = await page.evaluate(() => {
    const dialog = document.querySelector<HTMLDialogElement>("dialog.vx-assistant-dialog")!;
    const slots = Array.from(dialog.querySelectorAll<HTMLElement>(".vx-threads__slot"));
    const active = slots.find((slot) => !slot.hasAttribute("inert"))!;
    return slots.filter((slot) => slot !== active).map((slot) => {
      const pane = slot.querySelector(".vx-threads__pane")!;
      const style = getComputedStyle(pane);
      return { opacity: Number.parseFloat(style.opacity), inert: slot.hasAttribute("inert") };
    });
  });
  expect(rapidLeftovers.every((item) => item.opacity <= 0.001 && item.inert)).toBe(true);
  await tabs.nth(1).click();
  await waitForSwitchSettle(page);
  await expect.poll(() => active().locator(".vx-assistant-transcript").evaluate((node) => node.scrollTop)).toBe(36);
});

test("Lumen switches conversations directly in lite and reduced motion", async ({ page }) => {
  await openLumen(page, "lite");
  const dialog = page.locator("dialog.vx-assistant-dialog");
  const tabs = dialog.getByRole("tab");
  const add = dialog.getByRole("button", { name: "New conversation", exact: true });
  await add.click();
  await expect(tabs).toHaveCount(2);
  await expect.poll(() => page.evaluate(() => document.documentElement.dataset.effects)).toBe("lite");
  await waitForSwitchSettle(page);
  const lite = await sampleSwitch(page, 0);
  expect(lite.animations).toEqual([]);
  for (const frame of lite.frames.filter((item) => item.t >= lite.clickedAt - 1)) {
    for (const region of ["status", "transcript", "composer"] as const) {
      expect(frame[region].old, `lite ${region} old`).toBeLessThanOrEqual(0.01);
      expect(frame[region].new, `lite ${region} new`).toBeGreaterThan(0.99);
    }
    expect(Math.abs(frame.oldTx)).toBeLessThan(0.1);
    expect(Math.abs(frame.newTx)).toBeLessThan(0.1);
  }

  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect.poll(() => page.evaluate(() => document.documentElement.dataset.reducedMotion)).toBe("true");
  const reduced = await sampleSwitch(page, 1);
  expect(reduced.animations).toEqual([]);
  for (const frame of reduced.frames.filter((item) => item.t >= reduced.clickedAt - 1)) {
    for (const region of ["status", "transcript", "composer"] as const) {
      expect(frame[region].old, `reduced ${region} old`).toBeLessThanOrEqual(0.01);
      expect(frame[region].new, `reduced ${region} new`).toBeGreaterThan(0.99);
    }
    expect(Math.abs(frame.oldTx)).toBeLessThan(0.1);
    expect(Math.abs(frame.newTx)).toBeLessThan(0.1);
  }
});
