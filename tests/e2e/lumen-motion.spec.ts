// SPDX-License-Identifier: GPL-3.0-only
import { expect, test, type Page } from "@playwright/test";
import { installLauncherFixture } from "./fixtures";

const LONG = Array.from({ length: 16 }, (_, index) => `Paragraph ${index + 1} about Aurora stays readable.`).join("\n\n");

interface Sample { t: number; [key: string]: number }

/** Lumen with a chat that answers when the test says so: `__reply()` ends the turn. */
async function start(page: Page, options: { effects?: "full" | "lite"; hold?: boolean; report?: boolean } = {}) {
  await page.setViewportSize({ width: 1130, height: 740 });
  await installLauncherFixture(page, {
    language: "en-US",
    effects: options.effects ?? "full",
    assistant: { model: "gpt-4o-mini", baseUrl: "http://127.0.0.1:11434/v1" },
  });
  await page.addInitScript(({ reply, hold, report }) => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
      __VX_EMIT__: (name: string, payload: unknown) => void;
      __reply?: () => void; __child?: (state: string, tool?: string) => void;
    };
    const original = host.__TAURI_INTERNALS__.invoke;
    let turn = 0;
    host.__TAURI_INTERNALS__.invoke = async (name, args) => {
      const data = await original(name, args);
      if (name === "assistant_chat" && data) {
        const generation = ++turn;
        const sessionId = (args?.request as { sessionId: string }).sessionId;
        let seq = 0;
        host.__child = (state, tool) => host.__VX_EMIT__("lumen://child", {
          sessionId, turnGeneration: generation, childId: "reviewer", seq: ++seq, state, elapsedMs: seq * 100,
          ...(tool && { toolLabel: tool }),
        });
        if (hold) await new Promise<void>((done) => { host.__reply = done; });
        (data as { reply: string }).reply = reply;
        if (report) (data as { traces: unknown[] }).traces.push({
          id: "review", name: "delegate_task", arguments: {}, tier: "readOnly", status: "executed",
          child: {
            id: "reviewer", role: "troubleshooting", task: "Read the log", state: "completed", summary: "Six long pauses.",
            unknowns: ["The graphics driver."], calls: [],
            facts: Array.from({ length: 5 }, (_, index) => ({ source: "get_game_log", value: `Pause ${index + 1}` })),
          },
        });
      }
      return data;
    };
  }, { reply: options.report ? "Look at the report." : LONG, hold: options.hold ?? false, report: options.report ?? false });
  await page.goto("/");
  await page.locator("main").click({ position: { x: 5, y: 5 } });
}

async function open(page: Page) {
  await page.keyboard.press("Control+Shift+K");
  await expect(page.getByRole("dialog", { name: "Lumen" })).toBeVisible();
  await settled(page);
}

/** No finite animation is left inside the dialog and the transcript stands still. */
async function settled(page: Page) {
  await expect.poll(() => page.evaluate(async () => {
    const dialog = document.querySelector("dialog.vx-assistant-dialog")!;
    const view = [...dialog.querySelectorAll<HTMLElement>(".vx-threads__slot:not([inert]) .vx-assistant-transcript")].at(-1)!;
    const before = view.scrollTop;
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    return view.scrollTop === before && dialog.getAnimations({ subtree: true }).filter((animation) =>
      animation.playState === "running" && Number.isFinite(Number(animation.effect?.getComputedTiming().endTime))).length === 0;
  }), { timeout: 5000 }).toBe(true);
}

/** Runs `act` and reads `probe` on every frame for `ms`; both are page expressions. */
async function sample(page: Page, act: string, probe: string, ms: number): Promise<Sample[]> {
  return page.evaluate(([act, probe, ms]) => new Promise<Sample[]>((resolve) => {
    const read = new Function(`return (${probe})`) as () => Omit<Sample, "t">;
    const frames: Sample[] = [];
    // CSS transitions use the frame timestamp. A delayed callback can
    // otherwise report several distinct painted frames almost together.
    const from = Number(document.timeline.currentTime ?? performance.now());
    new Function(act as string)();
    const tick = (timestamp: number) => {
      const t = timestamp - from;
      frames.push({ t, ...read() } as Sample);
      if (t < Number(ms)) requestAnimationFrame(tick);
      else resolve(frames);
    };
    requestAnimationFrame(tick);
  }), [act, probe, ms] as const);
}

/** Drive the same timers, RAF callbacks and native transitions even if the GPU skips a whole fade. */
async function pacedSamples(page: Page, { native, layout, cssOnly }: { native?: string; layout?: boolean; cssOnly?: boolean } = {}) {
  if (!cssOnly) {
    // Pause once for the whole interaction. Start the virtual clock before the target
    // so that a delayed browser round trip cannot make pauseAt go backwards.
    const start = new Date();
    await page.clock.install({ time: new Date(start.getTime() - 60_000) });
    await page.clock.pauseAt(start);
  }
  const cdp = native && await page.context().newCDPSession(page);
  if (cdp) await cdp.send("Animation.enable");
  return async (act: string, probe: string, ms: number) => {
    // Hold the document timeline only until we capture the new native transitions.
    if (cdp) await cdp.send("Animation.setPlaybackRate", { playbackRate: 0 });
    const draw = await page.evaluateHandle(([act, probe, native, layout]) => {
      const read = new Function("return (" + probe + ")") as () => Omit<Sample, "t">;
      let running: Animation[] | undefined;
      new Function(act)();
      return async (t: number) => {
        if (native && t > 0) {
          // Keep the browser's original duration, delay and easing. Advance only running effects.
          running ??= [...document.querySelectorAll(native)].flatMap((node) => node.getAnimations())
            .filter((animation) => animation.playState === "running" && animation.playbackRate === 1);
          running = running.filter((animation) => {
            const active = t < Number(animation.effect?.getComputedTiming().endTime);
            animation.playbackRate = active ? 0 : 1;
            animation.currentTime = t;
            return active;
          });
        }
        // Let the browser lay out the changing report and paint the composer's native placeholder.
        if (layout) await new Promise<void>((done) => {
          const observer = new ResizeObserver(() => { observer.disconnect(); done(); });
          observer.observe(document.querySelector("dialog.vx-assistant-dialog")!);
        });
        return { t, ...read() } as Sample;
      };
    }, [act, probe, native, layout] as const);
    // Include the actual starting size. A fast ease can already be a third of the way at 16 ms.
    const frames = [await draw.evaluate((read) => read(0))];
    for (let t = 0; t < ms; t += 16) {
      if (!cssOnly) await page.clock.runFor(16);
      frames.push(await draw.evaluate((read, time) => read(time), t + 16));
      if (cdp && t === 0) await cdp.send("Animation.setPlaybackRate", { playbackRate: 1 });
    }
    return frames;
  };
}

const DIALOG = `document.querySelector("dialog.vx-assistant-dialog")`;
const SLOT = `${DIALOG}.querySelector(".vx-threads__slot:not([inert])")`;
const VIEW = `${SLOT}.querySelector(".vx-assistant-transcript")`;
const press = (name: string) =>
  `[...${DIALOG}.querySelectorAll("button")].find(item => item.getAttribute("aria-label") === ${JSON.stringify(name)}).click()`;

async function ask(page: Page, text: string) {
  const field = page.locator(".vx-threads__slot:not([inert]) .vx-assistant-composer textarea");
  await field.fill(text);
  await field.press("Enter");
}

test("Aurora checks that Lumen's glass keeps its frost while the window fades in and out", async ({ page }) => {
  await start(page);
  // Opacity on an ancestor cuts a backdrop filter off from the page behind it.
  const probe = `(() => {
    const surface = ${DIALOG}?.querySelector(".vx-assistant-surface");
    if (!surface || !surface.getClientRects().length) return { own: -1, around: 1 };
    let around = 1;
    for (let node = surface.parentElement; node; node = node.parentElement) around *= Number(getComputedStyle(node).opacity);
    return { own: Number(getComputedStyle(surface).opacity), around };
  })()`;
  const key = `document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "K", code: "KeyK", ctrlKey: true, shiftKey: true, bubbles: true }))`;
  const measure = await pacedSamples(page, { native: "dialog.vx-assistant-dialog, .vx-assistant-surface", cssOnly: true });
  for (const [name, act] of [["open", key], ["close", press("Close dialog")]] as const) {
    const frames = (await measure(act, probe, 500)).filter((frame) => frame.own >= 0);
    expect(frames.length, name).toBeGreaterThan(2);
    expect(Math.min(...frames.map((frame) => frame.around)), `${name}: opacity around the glass`).toBe(1);
    expect(frames.some((frame) => frame.own > 0.02 && frame.own < 0.98), `${name}: the glass itself fades`).toBe(true);
    await settled(page).catch(() => undefined);
  }
});

test("Lumen lets the welcome go and carries the message up from the composer", async ({ page }) => {
  await start(page, { hold: true });
  await open(page);
  const field = page.locator(".vx-assistant-composer textarea");
  await field.fill("Why does Aurora stutter?");
  const from = (await field.boundingBox())!;
  const measure = await pacedSamples(page, { native: ".vx-assistant-leaving", layout: true });
  const frames = await measure(`${DIALOG}.querySelector(".vx-assistant-composer button[type=submit]").click()`, `(() => {
    const leaving = ${DIALOG}.querySelector(".vx-assistant-leaving");
    const flying = ${DIALOG}.querySelector(".vx-assistant-sent");
    const bubble = ${DIALOG}.querySelector(".vx-assistant-message--user");
    const box = flying && flying.getBoundingClientRect();
    const field = ${DIALOG}.querySelector(".vx-assistant-composer textarea");
    return {
      leaving: leaving ? Number(getComputedStyle(leaving).opacity) : 0,
      flying: box ? 1 : 0, x: box ? box.left : 0, y: box ? box.top : 0,
      hint: field.value ? 0 : Number(getComputedStyle(field, "::placeholder").opacity), bottom: box ? box.bottom - field.getBoundingClientRect().top : 0,
      shown: bubble && Number(getComputedStyle(bubble).opacity) > 0 ? 1 : 0,
    };
  })()`, 700);
  expect(frames.filter((frame) => frame.leaving > 0.02 && frame.leaving < 0.98).length, "welcome fades").toBeGreaterThan(1);
  expect(frames.at(-1)!.leaving).toBe(0);
  const flight = frames.filter((frame) => frame.flying);
  expect(flight.length, "message travels").toBeGreaterThan(4);
  expect(Math.abs(flight[0].y - from.y), "starts on the typed text").toBeLessThan(from.height);
  expect(flight.every((frame) => !frame.shown), "never two copies").toBe(true);
  expect(Math.max(...flight.filter((frame) => frame.bottom > 12).map((frame) => frame.hint)), "no hint under the words").toBeLessThan(0.2);
  for (let index = 1; index < flight.length; index += 1) {
    expect(flight[index].y, "rises without turning back").toBeLessThanOrEqual(flight[index - 1].y + 0.5);
  }
  const last = frames.at(-1)!;
  expect([last.flying, last.shown]).toEqual([0, 1]);
  const landed = (await page.locator(".vx-assistant-message--user").boundingBox())!;
  expect(Math.abs(flight.at(-1)!.x - landed.x)).toBeLessThan(40);
  await page.evaluate(() => (window as unknown as { __reply(): void }).__reply());
});

test("Lumen glides to a finished answer instead of jumping", async ({ page }) => {
  await start(page, { hold: true });
  await open(page);
  await ask(page, "First");
  await expect.poll(() => page.evaluate(() => typeof (window as unknown as { __reply?: unknown }).__reply)).toBe("function");
  await page.waitForTimeout(700);
  const measure = await pacedSamples(page);
  const frames = await measure("window.__reply()",
    `({ top: ${VIEW}.scrollTop, rest: ${VIEW}.scrollHeight - ${VIEW}.clientHeight - ${VIEW}.scrollTop,
      jump: Number(getComputedStyle(${SLOT}.querySelector(".vx-assistant-jump")).opacity) })`, 1200);
  const end = frames.at(-1)!;
  expect(end.top, "the answer is longer than the view").toBeGreaterThan(100);
  expect(end.rest).toBeLessThan(2);
  const moving = frames.filter((frame) => frame.top > 1 && frame.top < end.top - 1);
  expect(moving.length, "the way down has frames in between").toBeGreaterThan(4);
  expect(Math.max(...frames.map((frame) => frame.jump)), "no way back is offered on the way").toBe(0);
});

test("Lumen stays at the latest message when the conversation tabs come and go", async ({ page }) => {
  await start(page);
  await open(page);
  await ask(page, "First");
  await expect(page.locator(".vx-assistant-message--assistant")).toBeVisible();
  await settled(page);
  const probe = `(() => {
    const first = ${DIALOG}.querySelector(".vx-threads__slot");
    const view = first.querySelector(".vx-assistant-transcript");
    return { jump: Number(getComputedStyle(first.querySelector(".vx-assistant-jump")).opacity),
      rest: view.scrollHeight - view.clientHeight - view.scrollTop };
  })()`;
  for (const [name, button] of [["open", "New conversation"], ["close", "Close current conversation"]] as const) {
    const frames = await sample(page, press(button), probe, 900);
    expect(Math.max(...frames.map((frame) => frame.jump)), `${name}: no way back is offered`).toBe(0);
    expect(frames.at(-1)!.rest, `${name}: still at the end`).toBeLessThan(2);
  }
  // Reading further up is the player's own choice: nothing pulls it back.
  const view = page.locator(".vx-assistant-transcript");
  await view.hover();
  await page.mouse.wheel(0, -160);
  await expect(page.locator(".vx-assistant-jump")).toHaveAttribute("data-visible", "true");
  await settled(page);
  const read = await view.evaluate((node) => node.scrollTop);
  await page.setViewportSize({ width: 1130, height: 700 });
  await page.waitForTimeout(400);
  expect(Math.abs(await view.evaluate((node) => node.scrollTop) - read)).toBeLessThan(3);
  await page.locator(".vx-assistant-jump").click();
  await settled(page);
  expect(await view.evaluate((node) => node.scrollHeight - node.clientHeight - node.scrollTop)).toBeLessThan(2);
});

test("Lumen develops a reply that arrives in one piece", async ({ page }) => {
  await start(page);
  await open(page);
  await page.locator(".vx-assistant-composer textarea").fill("First");
  const frames = await sample(page, `${DIALOG}.querySelector(".vx-assistant-composer button[type=submit]").click()`, `(() => {
    const body = ${SLOT}.querySelector(".vx-assistant-message--assistant .vx-markdown");
    const ranges = [...CSS.highlights.values()].flatMap(highlight => [...highlight]);
    return { shown: body ? 1 : 0, ink: body ? parseFloat(getComputedStyle(body).getPropertyValue("--last-ink")) : -1,
      share: body ? ranges.reduce((sum, range) => sum + range.toString().length, 0) / body.textContent.length : -1 };
  })()`, 2000);
  const reply = frames.filter((frame) => frame.shown);
  expect(reply[0].share, "no part of it is there at once").toBeGreaterThan(0.99);
  expect(reply[0].ink).toBeLessThan(40);
  expect(new Set(reply.map((frame) => Math.round(frame.share * 100))).size, "it settles part by part").toBeGreaterThan(3);
  expect(reply.at(-1)!.share).toBe(0);
});

/** A size passes through the middle and takes its time, however many frames a busy machine draws. */
function glides(frames: Sample[], key: string, full: number, name: string) {
  const between = frames.filter((frame) => frame[key] > full * 0.03 && frame[key] < full * 0.97);
  expect(between.length, `${name} has sizes in between`).toBeGreaterThan(0);
  const before = frames[Math.max(0, frames.indexOf(between[0]) - 1)];
  const after = frames[frames.indexOf(between.at(-1)!) + 1];
  expect(after.t - before.t, `${name} takes its time`).toBeGreaterThan(80);
}

test("Aurora checks that Lumen's approval card opens its own space and keeps the latest message in view", async ({ page }) => {
  await start(page);
  await page.evaluate(async () => {
    const { invoke } = (window as unknown as {
      __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<{ config: Record<string, unknown> }> };
    }).__TAURI_INTERNALS__;
    const { config } = await invoke("bootstrap");
    await invoke("save_config", { config: { ...config, assistantPermission: "controlled" } });
  });
  await open(page);
  await ask(page, "First");
  await expect(page.locator(".vx-assistant-message--assistant")).toBeVisible();
  await settled(page);
  const probe = `(() => {
    const card = ${SLOT}.querySelector(".vx-assistant-approval");
    const lock = ${SLOT}.querySelector(".vx-assistant-locked");
    const sent = ${SLOT}.querySelector(".vx-assistant-sent");
    return { card: card ? card.getBoundingClientRect().height : 0, lock: lock ? lock.getBoundingClientRect().height : 0,
      above: sent ? ${VIEW}.getBoundingClientRect().top - sent.getBoundingClientRect().top - (parseFloat(sent.style.clipPath.slice(6)) || 0) : 0,
      jump: Number(getComputedStyle(${SLOT}.querySelector(".vx-assistant-jump")).opacity),
      rest: ${VIEW}.scrollHeight - ${VIEW}.clientHeight - ${VIEW}.scrollTop };
  })()`;
  const field = page.locator(".vx-assistant-composer textarea");
  await field.fill("Change the notes");
  const measure = await pacedSamples(page, { native: ".vx-assistant-approval, .vx-assistant-locked" });
  const opened = await measure(`${DIALOG}.querySelector(".vx-assistant-composer button[type=submit]").click()`, probe, 1200);
  const closed = await measure(`[...${SLOT}.querySelectorAll(".vx-assistant-approval button")].at(-1).click()`, probe, 1200);
  for (const [name, frames] of [["open", opened], ["close", closed]] as const) {
    const full = Math.max(...frames.map((frame) => frame.card));
    expect(full, name).toBeGreaterThan(100);
    glides(frames, "card", full, `${name}: the card`);
    const line = Math.max(...frames.map((frame) => frame.lock));
    glides(frames, "lock", line, `${name}: the line under it`);
    expect(Math.max(...frames.map((frame) => frame.above)), `${name}: a sent message stays inside the transcript`).toBeLessThan(4);
    expect(Math.max(...frames.map((frame) => frame.jump)), `${name}: no way back is offered`).toBe(0);
    expect(frames.at(-1)!.rest, `${name}: still at the end`).toBeLessThan(2);
  }
  expect(closed.at(-1)!.card).toBe(0);
});

test("Lumen glides to a report's details as they open", async ({ page }) => {
  await start(page, { report: true });
  await open(page);
  await ask(page, "First");
  await expect(page.locator(".vx-assistant-child__toggle").last()).toBeVisible();
  await ask(page, "Second");
  await expect(page.locator(".vx-assistant-child__toggle")).toHaveCount(2);
  await settled(page);
  const measure = await pacedSamples(page, { layout: true });
  const frames = await measure(`[...${SLOT}.querySelectorAll(".vx-assistant-child__toggle")].at(-1).click()`, `(() => {
    const top = ${VIEW}.scrollTop;
    return { top, inside: [...${SLOT}.querySelectorAll(".vx-assistant-child__toggle")].at(-1).getBoundingClientRect().top - ${VIEW}.getBoundingClientRect().top };
  })()`, 900);
  const from = frames[0].top;
  const to = frames.at(-1)!.top;
  expect(to - from, "the details need the room").toBeGreaterThan(40);
  expect(frames.filter((frame) => frame.top > from + 1 && frame.top < to - 1).length, "places in between").toBeGreaterThan(5);
  const steps = frames.slice(1).map((frame, index) => frame.top - frames[index].top);
  expect(Math.max(...steps), "no step takes half the way").toBeLessThan((to - from) / 2);
  expect(Math.min(...steps), "never back").toBeGreaterThan(-1.5);
  expect(frames.at(-1)!.inside, "the button stays in reach").toBeGreaterThanOrEqual(-1);
});

test("Lumen dissolves from one sub-agent step to the next", async ({ page }) => {
  await start(page, { hold: true });
  await open(page);
  await ask(page, "First");
  await expect.poll(() => page.evaluate(() => typeof (window as unknown as { __child?: unknown }).__child)).toBe("function");
  await page.waitForTimeout(700);
  const probe = `(() => {
    const items = [...${DIALOG}.querySelectorAll(".vx-assistant-thinking__child")].map(node => Number(getComputedStyle(node).opacity));
    return { count: items.length, first: items[0] ?? -1, last: items.at(-1) ?? -1 };
  })()`;
  await page.evaluate(() => (window as unknown as { __child(state: string): void }).__child("queued"));
  await expect(page.locator(".vx-assistant-thinking__child")).toHaveCount(1);
  await settled(page);
  const measure = await pacedSamples(page, { native: ".vx-assistant-thinking__child" });
  const swap = await measure(`window.__child("running", "get_game_log")`, probe, 500);
  expect(swap.some((frame) => frame.count === 2 && frame.first > 0.02 && frame.first < 0.98), "the old line fades out").toBe(true);
  expect(swap.at(-1)).toMatchObject({ count: 1, last: 1 });
  const leave = await measure(`window.__child("completed")`, probe, 500);
  expect(leave.some((frame) => frame.last > 0.02 && frame.last < 0.98), "the last line fades out").toBe(true);
  expect(leave.at(-1)!.count).toBe(0);
  await page.evaluate(() => (window as unknown as { __reply(): void }).__reply());
});

test("Lumen shows the sent message at once without full motion", async ({ page }) => {
  await start(page, { effects: "lite" });
  await open(page);
  await ask(page, "First");
  await expect(page.locator(".vx-assistant-message--user")).toBeVisible();
  await expect(page.locator(".vx-assistant-sent, .vx-assistant-leaving")).toHaveCount(0);
});
