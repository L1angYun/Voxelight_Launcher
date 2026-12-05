// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  partitionTrajectorySteps,
  StepTrajectory,
  trajectoryOutcome,
  type StepTrajectoryItem,
} from "./StepTrajectory";

let container: HTMLDivElement;
let root: Root;

function makeStep(
  id: string,
  status: StepTrajectoryItem["status"] = "ok",
  overrides: Partial<StepTrajectoryItem> = {},
): StepTrajectoryItem {
  return {
    id,
    label: `Step ${id}`,
    status,
    statusLabel: status,
    ...overrides,
  };
}

describe("StepTrajectory", () => {
  beforeEach(() => {
    (globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("partitions long trajectories while keeping start, tail, and alerts pinned", () => {
    const steps = [
      makeStep("1", "ok"),
      makeStep("2", "ok"),
      makeStep("3", "error"),
      makeStep("4", "ok"),
      makeStep("5", "ok"),
      makeStep("6", "ok"),
      makeStep("7", "ok"),
    ];
    const entries = partitionTrajectorySteps(steps, 5);
    expect(entries).toEqual([
      { kind: "step", step: steps[0], index: 0 },
      { kind: "step", step: steps[1], index: 1 },
      { kind: "step", step: steps[2], index: 2 },
      { kind: "collapsed", id: "collapsed-3", count: 2 },
      { kind: "step", step: steps[5], index: 5 },
      { kind: "step", step: steps[6], index: 6 },
    ]);
  });

  it("computes trajectory outcome across ok, running, and error states", () => {
    expect(trajectoryOutcome([makeStep("1", "ok"), makeStep("2", "ok")])).toBe("complete");
    expect(trajectoryOutcome([makeStep("1", "ok"), makeStep("2", "error")])).toBe("failed");
    expect(trajectoryOutcome([makeStep("1", "ok"), makeStep("2", "warn")])).toBe("active");
    expect(trajectoryOutcome([makeStep("1", "ok"), makeStep("2", "running")])).toBe("active");
  });

  it("renders connected steps, expands collapsed middle steps, and re-collapses", async () => {
    const steps = Array.from({ length: 7 }, (_, i) => makeStep(String(i + 1), "ok"));

    await act(async () => {
      root.render(
        createElement(StepTrajectory, {
          steps,
          ariaLabel: "Execution steps",
          expandLabel: (count) => `Show ${count} more steps`,
          collapseLabel: "Collapse steps",
        }),
      );
    });

    const list = container.querySelector<HTMLOListElement>("ol.vx-step-trajectory")!;
    expect(list.dataset.outcome).toBe("complete");
    expect(container.querySelectorAll(".vx-step-trajectory__item")).toHaveLength(3);
    // The status is carried by visible text, not by the node colour alone.
    // The [ok] glyph is aria-hidden decoration for high contrast, so read the
    // label span rather than the wrapper's whole textContent.
    expect([...container.querySelectorAll(".vx-step-trajectory__status")].map((node) =>
      node.querySelector(".vx-step-trajectory__hc-glyph + span")?.textContent))
      .toEqual(["ok", "ok", "ok"]);

    const expandButton = container.querySelector<HTMLButtonElement>(".vx-step-trajectory__toggle")!;
    expect(expandButton.textContent).toBe("Show 4 more steps");
    expect(expandButton.getAttribute("aria-expanded")).toBe("false");

    expandButton.focus();
    await act(async () => expandButton.click());
    expect(container.querySelectorAll(".vx-step-trajectory__item")).toHaveLength(7);

    const collapseButton = container.querySelector<HTMLButtonElement>(".vx-step-trajectory__toggle")!;
    expect(collapseButton.textContent).toBe("Collapse steps");
    expect(collapseButton.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(collapseButton);

    await act(async () => collapseButton.click());
    expect(container.querySelectorAll(".vx-step-trajectory__item")).toHaveLength(3);
    expect(document.activeElement).toBe(container.querySelector(".vx-step-trajectory__toggle"));
  });

  it("settles completed steps with opacity only, without the scale bounce", () => {
    const css = readFileSync("src/components/ui/step-trajectory.css", "utf8");
    const block = /@keyframes\s+vx-step-complete\s*\{([\s\S]*?)\n\}/.exec(css)?.[1] ?? "";
    expect(block).toContain("opacity:");
    expect(block).not.toContain("scale(");
    expect(block).not.toContain("transform");
  });

  it("draws the 2px timeline and the four status shapes from tokens", () => {
    const css = readFileSync("src/components/ui/step-trajectory.css", "utf8");
    expect(css).toMatch(/\.vx-step-trajectory__connector \{[^}]*border-inline-start: 2px dotted var\(--border-strong\);/);
    expect(css).toMatch(/\.vx-step-trajectory__item\[data-step-status="ok"\] \.vx-step-trajectory__node \{[^}]*background: var\(--success\);/);
    expect(css).toMatch(/\.vx-step-trajectory__item\[data-step-status="warn"\] \.vx-step-trajectory__node \{[^}]*transform: rotate\(45deg\) scale\(\.85\);/);
    expect(css).toMatch(/\.vx-step-trajectory__item\[data-step-status="error"\] \.vx-step-trajectory__node \{[^}]*background: var\(--danger\);/);
  });
});
