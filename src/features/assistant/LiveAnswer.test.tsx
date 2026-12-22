// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { MOTION, type MotionTier } from "../../design/motion";
import { createLiveAnswer, LiveAnswer } from "./LiveAnswer";
import { useFinalInk } from "./streamInk";

let tier: MotionTier = "full";
vi.mock("../../design/useMotionTier", () => ({ useMotionTier: () => ({ tier }) }));
vi.mock("react-i18next", () => ({ useTranslation: () => ({ t: () => "Lumen" }) }));

const interval = MOTION.duration.content * 1000;

/** jsdom has neither highlights nor animations. */
function stage() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const highlights = new Map<string, Set<Range>>();
  vi.stubGlobal("CSS", { highlights });
  vi.stubGlobal("Highlight", Set);
  const host = document.createElement("div");
  const root = createRoot(host);
  const animate = vi.fn((_frames: Keyframe[], _options: KeyframeAnimationOptions) => ({ cancel: vi.fn() }));
  const original = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "animate");
  Object.defineProperty(HTMLElement.prototype, "animate", { configurable: true, value: animate });
  onTestFinished(async () => {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
    if (original) Object.defineProperty(HTMLElement.prototype, "animate", original);
    else Reflect.deleteProperty(HTMLElement.prototype, "animate");
  });
  return { highlights, host, root, animate };
}

describe("Aurora streaming display", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    tier = "full";
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("groups tiny snapshots on a fixed deadline and skips superseded fragments", () => {
    const writing = vi.fn();
    const answer = createLiveAnswer(writing);
    const fragments: string[] = [];
    answer.subscribe(() => fragments.push(answer.read()));
    answer.show("A");
    answer.show("Au");
    answer.show("Auro");
    expect(fragments).toEqual([]);
    expect(writing).not.toHaveBeenCalled();
    vi.advanceTimersByTime(interval);
    answer.show("Auror");
    vi.advanceTimersByTime(interval - 1);
    answer.show("Aurora");
    expect(fragments).toEqual(["Auro"]);
    vi.advanceTimersByTime(1);
    expect(fragments).toEqual(["Auro", "Aurora"]);
    expect(writing.mock.calls).toEqual([[true]]);
    const burst = "Aurora".repeat(2000);
    answer.show(burst);
    vi.advanceTimersByTime(interval);
    expect(fragments).toEqual(["Auro", "Aurora", burst]);
  });

  it("retracts immediately, drops a tool preamble and never replays a stopped turn", () => {
    const writing = vi.fn();
    const answer = createLiveAnswer(writing);
    answer.show("Aurora preliminary");
    answer.show("Aurora preliminary unseen");
    answer.show("Aurora");
    expect(answer.read()).toBe("Aurora");
    answer.show("Aurora pending");
    answer.show("");
    vi.advanceTimersByTime(interval);
    expect(answer.read()).toBe("");
    answer.show("A");
    answer.stop();
    answer.show("Aurora late");
    expect(vi.getTimerCount()).toBe(0);
    expect(writing.mock.calls).toEqual([[true], [false]]);
  });

  it("highlights only new rendered text across Markdown blocks and leaves no copyable decoration", async () => {
    const { highlights, host, root, animate } = stage();
    const follow = vi.fn();
    const answer = createLiveAnswer(vi.fn());
    const view = () => createElement(LiveAnswer, { answer, follow });
    const fragment = () => Array.from(highlights.get("vx-text-reveal") ?? [], range => range.toString()).join("");
    const append = async (text: string) => act(async () => {
      answer.show(text);
      vi.advanceTimersByTime(interval);
    });

    const first = "**Aurora** 🌌";
    answer.show(first);
    await act(async () => root.render(view()));
    expect(fragment()).toBe("Aurora 🌌");
    const strong = host.querySelector("strong");
    const more = first + " and `code`\n\n| One | Two |\n|---|---|\n| A | B |\n\n~~~ts\nconst n = 1;";
    await append(more);
    expect(fragment()).toBe(" and codeOneTwoABconst n = 1;");
    // The previous ink must not snap fully opaque with the next update.
    const fading = () => Array.from(highlights.values(), ranges => Array.from(ranges, range => range.toString()).join("")).join("");
    expect(fading()).toContain("Aurora 🌌");
    await append(more + " // Aurora");
    expect(fragment()).toBe(" // Aurora");
    expect(fading()).toContain("const n = 1;");
    await append(more + " // Aurora!");
    expect(fading()).not.toContain("Aurora 🌌");
    expect(host.querySelector("strong")).toBe(strong);
    expect(follow).toHaveBeenCalledTimes(4);
    expect(host.querySelector("pre code")?.textContent).toBe("const n = 1; // Aurora!");
    expect(host.querySelectorAll("td")).toHaveLength(2);
    expect(host.querySelector(".vx-markdown")?.textContent).toBe("Aurora 🌌 and codeOneTwoABconst n = 1; // Aurora!");
    expect(host.querySelector("[data-answer-preview]")?.hasAttribute("inert")).toBe(true);

    await append("Aurora **pending");
    const pending = host.querySelector("strong");
    expect(pending?.textContent).toBe("pending");
    await append("Aurora **pending*");
    expect(host.querySelector(".vx-markdown")?.textContent).toBe("Aurora pending");
    await append("Aurora **pending**");
    expect(host.querySelector("strong")).toBe(pending);
    expect(fragment()).not.toContain("*");
    await append("**Aurora");
    await append("**Aurora** is ready");
    expect(fragment()).toBe(" is ready");
    await append("Aurora **pending**");
    // A busy renderer may commit the final DOM after the preview's
    // animation has expired. Only the unseen suffix should start then.
    const handedOff = performance.now();
    const handoff = answer.ink.handoff();
    function Final() {
      return createElement("div", { ref: useFinalInk(handoff) }, "Aurora pending complete");
    }
    const clock = vi.spyOn(performance, "now").mockReturnValue(handedOff + 1000);
    try {
      await act(async () => root.render(createElement(Final)));
      expect(fragment()).toBe(" complete");
      await act(async () => root.render(null));
      clock.mockReturnValue(handedOff + 2000);
      await act(async () => root.render(createElement(Final)));
      expect(highlights.size).toBe(0);
    } finally {
      clock.mockRestore();
    }

    tier = "fade";
    await act(async () => root.render(view()));
    await append("Aurora **pending** now");
    expect(fragment()).toBe(" now");
    tier = "none";
    await act(async () => root.render(view()));
    expect(highlights.size).toBe(0);
    const calls = animate.mock.calls.length;
    await append("Aurora **pending** now complete");
    expect(animate).toHaveBeenCalledTimes(calls);
    expect(host.textContent).toContain("now complete");
  });

  it.each(["Aurora 🌌🌌 has started.", "OK"])("develops %j in reading order when it arrives in one piece", async (reply) => {
    const { highlights, root, animate } = stage();
    const handoff = createLiveAnswer(vi.fn()).ink.handoff();
    function Final() {
      return createElement("div", { ref: useFinalInk(handoff) }, reply);
    }
    const clock = vi.spyOn(performance, "now").mockReturnValue(1000);
    onTestFinished(() => clock.mockRestore());
    await act(async () => root.render(createElement(Final)));
    const parts = [...highlights.values()].flatMap((ranges) => [...ranges]).sort((a, b) => a.startOffset - b.startOffset).map(String);
    expect(parts.join("")).toBe(reply);
    expect(parts.join("|"), "no character is cut in half").not.toMatch(/[\ud800-\udbff]\|/);
    expect(parts.length).toBeGreaterThan(1);
    expect(animate.mock.calls.map(([, options]) => Math.abs(options.delay!))).toEqual(parts.map((_, index) => index * interval));

    // Coming back to the conversation later does not play it again.
    await act(async () => root.render(null));
    clock.mockReturnValue(3000);
    await act(async () => root.render(createElement(Final)));
    expect(highlights.size).toBe(0);
  });
});
