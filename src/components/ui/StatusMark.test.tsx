// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  latencyBandToStatus,
  resolveStatusMark,
  STATUS_MARK_MAP,
  StatusMark,
  weaveKindToStatus,
  type StatusMarkState,
} from "./StatusMark";

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

function render(node: React.ReactNode) {
  return act(async () => {
    root.render(node);
  });
}

describe("StatusMark", () => {
  it.each([
    { state: "ok", shape: "square", tone: "success" },
    { state: "running", shape: "square", tone: "success" },
    { state: "online", shape: "square", tone: "success" },
    { state: "good", shape: "square", tone: "success" },
    { state: "slow", shape: "square", tone: "warning" },
    { state: "warn", shape: "square", tone: "warning" },
    { state: "warning", shape: "square", tone: "warning" },
    { state: "offline", shape: "hollow", tone: "warning" },
    { state: "stopped", shape: "hollow", tone: "muted" },
    { state: "error", shape: "diamond", tone: "danger" },
    { state: "unknown", shape: "diamond-compact", tone: "muted" },
    { state: "busy", shape: "square", tone: "info" },
    { state: "starting", shape: "square", tone: "info" },
  ] as const)("maps $state to shape=$shape and tone=$tone", async ({ state, shape, tone }) => {
    const resolved = resolveStatusMark(state);
    expect(resolved.shape).toBe(shape);
    expect(resolved.tone).toBe(tone);
    expect(STATUS_MARK_MAP[state]).toMatchObject({ shape, tone });

    await render(<StatusMark state={state} />);
    const mark = container.querySelector<HTMLElement>(".vx-status-mark")!;
    expect(mark.dataset.state).toBe(state);
    expect(mark.dataset.shape).toBe(shape);
    expect(mark.dataset.tone).toBe(tone);
    expect(mark.getAttribute("aria-hidden")).toBe("true");
    expect(mark.querySelector(".vx-status-mark__glyph")?.getAttribute("aria-hidden")).toBe("true");
  });

  it("supports sm and md size variants", async () => {
    await render(
      <>
        <StatusMark state="ok" size="sm" />
        <StatusMark state="ok" size="md" />
      </>,
    );

    const marks = container.querySelectorAll<HTMLElement>(".vx-status-mark");
    expect(marks[0].classList.contains("vx-status-mark--sm")).toBe(true);
    expect(marks[0].dataset.size).toBe("sm");
    expect(marks[1].classList.contains("vx-status-mark--md")).toBe(true);
    expect(marks[1].dataset.size).toBe("md");
  });

  it("renders sr-only label when hideLabel is true (default) and visible label when hideLabel is false", async () => {
    await render(
      <>
        <StatusMark state="online" label="Server online" />
        <StatusMark state="error" label="Launch failed" hideLabel={false} />
      </>,
    );

    const marks = container.querySelectorAll<HTMLElement>(".vx-status-mark");
    expect(marks[0].getAttribute("aria-hidden")).toBeNull();
    expect(marks[0].querySelector(".vx-status-mark__glyph")?.getAttribute("aria-hidden")).toBe("true");
    const srLabel = marks[0].querySelector(".sr-only");
    expect(srLabel?.textContent).toBe("Server online");
    expect(marks[0].querySelector(".vx-status-mark__label")).toBeNull();

    expect(marks[1].getAttribute("aria-hidden")).toBeNull();
    const visibleLabel = marks[1].querySelector(".vx-status-mark__label");
    expect(visibleLabel?.textContent).toBe("Launch failed");
    expect(marks[1].querySelector(".sr-only")).toBeNull();
  });

  it("renders StatusWeave when variant is weave", async () => {
    await render(
      <>
        <StatusMark state="busy" variant="weave" label="Downloading" />
        <StatusMark state="running" variant="weave" />
      </>,
    );

    const weaves = container.querySelectorAll<HTMLElement>(".vx-status-weave");
    expect(weaves).toHaveLength(2);
    expect(weaves[0].dataset.weaveStatus).toBe("downloading");
    expect(weaves[1].dataset.weaveStatus).toBe("running");
  });

  it("provides latencyBandToStatus and weaveKindToStatus mappers", () => {
    expect(latencyBandToStatus("good")).toBe("good");
    expect(latencyBandToStatus("slow")).toBe("slow");
    expect(latencyBandToStatus("offline")).toBe("offline");
    expect(latencyBandToStatus("unknown")).toBe("unknown");

    expect(weaveKindToStatus("ready")).toBe("ok");
    expect(weaveKindToStatus("running")).toBe("running");
    expect(weaveKindToStatus("downloading")).toBe("busy");
    expect(weaveKindToStatus("paused")).toBe("stopped");
    expect(weaveKindToStatus("error")).toBe("error");

    const allStates: StatusMarkState[] = [
      "ok", "running", "online", "good", "slow", "warn", "warning",
      "offline", "stopped", "error", "unknown", "busy", "starting",
    ];
    for (const state of allStates) {
      expect(resolveStatusMark(state).state).toBe(state);
    }
  });
});
