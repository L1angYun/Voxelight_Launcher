// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  evaluatePreflightStatuses,
  PreflightChecklist,
  type PreflightItem,
} from "./PreflightChecklist";

let container: HTMLDivElement;
let root: Root;

describe("PreflightChecklist", () => {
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

  it("evaluates preflight statuses accurately from configuration inputs", () => {
    expect(
      evaluatePreflightStatuses({
        hasIssue: false,
        accountName: "Steve",
        javaPath: "",
        javaAutoDownload: true,
        memoryMode: "auto",
        maxMemoryMb: null,
      }),
    ).toEqual({ files: "ok", account: "ok", java: "ok", memory: "ok" });

    expect(
      evaluatePreflightStatuses({
        hasIssue: true,
        accountName: null,
        javaPath: "",
        javaAutoDownload: false,
        memoryMode: "manual",
        maxMemoryMb: 1024,
      }),
    ).toEqual({ files: "error", account: "warn", java: "warn", memory: "warn" });
  });

  it("renders all checklist items with semantic status attributes", async () => {
    const items: PreflightItem[] = [
      { id: "files", label: "Files", detail: "Ready", status: "ok" },
      { id: "account", label: "Account", detail: "No account", status: "warn" },
      { id: "java", label: "Java", detail: "Auto", status: "ok" },
      { id: "memory", label: "Memory", detail: "4096 MB", status: "ok" },
    ];

    await act(async () => {
      root.render(createElement(PreflightChecklist, { title: "Launch readiness", items }));
    });

    const region = container.querySelector('[role="region"]');
    expect(region?.getAttribute("aria-label")).toBe("Launch readiness");
    const rows = [...container.querySelectorAll<HTMLElement>(".vx-preflight__item")];
    expect(rows).toHaveLength(4);
    expect(rows.map((row) => row.dataset.status)).toEqual(["ok", "warn", "ok", "ok"]);
  });
});
