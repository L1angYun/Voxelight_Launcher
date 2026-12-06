// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runThemeWaveTransition } from "./themeTransition";

type Transition = { finished: Promise<void>; ready: Promise<void>; updateCallbackDone: Promise<void>; skipTransition: ReturnType<typeof vi.fn> };

let transition: Transition;
let start: ReturnType<typeof vi.fn>;

beforeEach(() => {
  document.documentElement.dataset.theme = "light";
  start = vi.fn((update: () => void) => {
    update();
    transition = { finished: Promise.resolve(), ready: Promise.resolve(), updateCallbackDone: Promise.resolve(), skipTransition: vi.fn() };
    return transition;
  });
  Object.defineProperty(document, "startViewTransition", { configurable: true, value: start });
});

afterEach(() => {
  Reflect.deleteProperty(document, "startViewTransition");
  delete document.documentElement.dataset.theme;
  delete document.documentElement.dataset.themeWave;
  document.body.replaceChildren();
});

describe("runThemeWaveTransition", () => {
  it("closes an open menu before the old-state snapshot is taken", () => {
    const menu = document.createElement("div");
    menu.setAttribute("popover", "manual");
    Object.defineProperty(menu, "matches", { value: (selector: string) => selector === ":popover-open" });
    const hide = vi.fn();
    menu.hidePopover = hide;
    document.body.append(menu);
    runThemeWaveTransition({ apply: () => { document.documentElement.dataset.theme = "dark"; }, enabled: true });
    expect(hide).toHaveBeenCalledTimes(1);
    expect(hide.mock.invocationCallOrder[0]).toBeLessThan(start.mock.invocationCallOrder[0]);
  });

  it("arms the wave only once the view transition is ready, then releases it on finish", async () => {
    let ready!: () => void;
    let finish!: () => void;
    start.mockImplementationOnce((update: () => void) => {
      update();
      transition = {
        finished: new Promise<void>((resolve) => { finish = resolve; }),
        ready: new Promise<void>((resolve) => { ready = resolve; }),
        updateCallbackDone: Promise.resolve(),
        skipTransition: vi.fn(),
      };
      return transition;
    });
    runThemeWaveTransition({ apply: () => { document.documentElement.dataset.theme = "dark"; }, enabled: true });
    await Promise.resolve();
    // The snapshot is still being captured: no animation may run yet.
    expect(document.documentElement.dataset.themeWave).toBeUndefined();
    ready();
    await Promise.resolve();
    expect(document.documentElement.dataset.themeWave).toBe("running");
    finish();
    await Promise.resolve(); await Promise.resolve();
    expect(document.documentElement.dataset.themeWave).toBeUndefined();
  });

  it("plays the wave when the theme changes and skips it when the theme stays", async () => {
    runThemeWaveTransition({ apply: () => { document.documentElement.dataset.theme = "dark"; }, enabled: true });
    await Promise.resolve(); await Promise.resolve();
    expect(transition.skipTransition).not.toHaveBeenCalled();

    const apply = vi.fn();
    runThemeWaveTransition({ apply, enabled: true });
    await Promise.resolve(); await Promise.resolve();
    expect(apply).toHaveBeenCalledTimes(1);
    expect(transition.skipTransition).toHaveBeenCalledTimes(1);
  });

  it("applies directly without a transition when the wave is not allowed", () => {
    const apply = vi.fn();
    runThemeWaveTransition({ apply, enabled: false });
    expect(apply).toHaveBeenCalledTimes(1);
    expect(start).not.toHaveBeenCalled();
  });

  it("does not create a view transition when the resolved theme does not change", () => {
    const apply = vi.fn(() => { document.documentElement.dataset.theme = "light"; });
    runThemeWaveTransition({ apply, enabled: true, nextTheme: "light" });
    expect(apply).toHaveBeenCalledTimes(1);
    expect(start).not.toHaveBeenCalled();
  });

  it("plays the wave when the named target differs from the current theme", () => {
    const apply = vi.fn(() => { document.documentElement.dataset.theme = "dark"; });
    runThemeWaveTransition({ apply, enabled: true, nextTheme: "dark" });
    expect(apply).toHaveBeenCalledTimes(1);
    expect(start).toHaveBeenCalledTimes(1);
    expect(transition.skipTransition).not.toHaveBeenCalled();
  });
});
