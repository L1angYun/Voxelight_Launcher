// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useJellyControl } from "../../components/ui/useJellyControl";

function TestControl({ staticMotion = false }: { staticMotion?: boolean }) {
  const jelly = useJellyControl<HTMLDivElement>(staticMotion);
  return createElement("div", { ref: jelly.ref, className: "jelly-host", ...jelly.handlers }, "Host");
}

describe("useJellyControl settle cleanup", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("clears transient jelly variables and sets data-glass-live='false' while preserving --jelly-matrix after springs settle", async () => {
    const rafQueue = new Map<number, (now: number) => void>();
    let rafId = 0;
    vi.stubGlobal("requestAnimationFrame", (cb: (now: number) => void) => {
      const id = ++rafId;
      rafQueue.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      rafQueue.delete(id);
    });

    await act(async () => {
      root.render(createElement(TestControl, { staticMotion: false }));
    });
    const host = container.querySelector<HTMLElement>(".jelly-host")!;
    expect(host.dataset.glassLive).toBe("false");

    await act(async () => {
      host.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 10, clientY: 10 }));
    });
    let now = 0;
    for (let i = 0; i < 6 && rafQueue.size > 0; i += 1) {
      const [id, cb] = [...rafQueue][0];
      rafQueue.delete(id);
      now += 16;
      await act(async () => cb(now));
    }
    expect(host.dataset.glassLive).toBe("true");
    expect(host.style.getPropertyValue("--jelly-press")).not.toBe("");
    expect(host.style.getPropertyValue("--jelly-matrix")).not.toBe("");

    await act(async () => {
      host.dispatchEvent(new MouseEvent("pointerup", { bubbles: true }));
    });
    for (let i = 0; i < 120 && rafQueue.size > 0; i += 1) {
      const [id, cb] = [...rafQueue][0];
      rafQueue.delete(id);
      now += 16;
      await act(async () => cb(now));
    }

    expect(rafQueue.size).toBe(0);
    expect(host.dataset.glassLive).toBe("false");
    expect(host.style.getPropertyValue("--jelly-matrix")).toMatch(/^matrix\(/);
    expect(host.style.getPropertyValue("--jelly-press")).toBe("");
    expect(host.style.getPropertyValue("--jelly-bend-x")).toBe("");
    expect(host.style.getPropertyValue("--jelly-bend-y")).toBe("");
    expect(host.style.getPropertyValue("--jelly-stretch")).toBe("");
    expect(host.style.getPropertyValue("--jelly-heading")).toBe("");
    expect(host.style.getPropertyValue("--jelly-energy")).toBe("");
  });
});
