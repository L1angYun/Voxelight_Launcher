// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import type { Progress } from "../../lib/launcher";
import { stageKeyFor } from "./launchConsoleHelpers";

const progress = (stage: string): Progress => ({
  taskId: "launch-fixture", operation: "launch", versionId: "1.21.1", stage,
  completed: 0, total: 10, bytesCompleted: 0, bytesTotal: 0, message: "",
});

describe("launch console stage keys", () => {
  it("maps the download task's java-runtime stage to Home's java label", () => {
    expect(stageKeyFor("preparing", progress("java-runtime"))).toBe("java");
    expect(stageKeyFor("preparing", progress("download"))).toBe("download");
    expect(stageKeyFor("preparing", null)).toBe("queued");
    expect(stageKeyFor("starting", progress("complete"))).toBe("starting");
    expect(stageKeyFor("running", progress("java-runtime"))).toBe("running");
  });
});
