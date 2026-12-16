// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { noticePlacement } from "./noticePolicy";

const on = (page: string) => ({ page, homeInstanceId: "fixture-world" });
const home = on("home");

describe("noticePlacement", () => {
  it("suppresses launch, stop, cancel, and normal/requested exit notices on Home", () => {
    expect(noticePlacement("game.launched", undefined, home)).toBe("none");
    expect(noticePlacement("game.launchedNamed", { name: "1.21.1" }, home)).toBe("none");
    expect(noticePlacement("game.stopped", undefined, home)).toBe("none");
    expect(noticePlacement("game.exited", { code: 0 }, home)).toBe("none");
    expect(noticePlacement("game.exitedNamed", { name: "1.21.1", code: 0 }, home)).toBe("none");
    expect(noticePlacement("game.exitedNamed", { name: "1.21.1", code: 1, requestedStop: true }, home)).toBe("none");
    expect(noticePlacement("game.exited", { code: "—" }, home)).toBe("none");
    // The home launch console shows the cancellation in place.
    expect(noticePlacement("preparation.cancelRequested", undefined, home)).toBe("none");
  });

  it("shows launch, normal exit, stop, and cancel notices on non-home pages", () => {
    expect(noticePlacement("game.launched", undefined, on("library"))).toBe("toast");
    expect(noticePlacement("game.launchedNamed", { name: "1.21.1" }, on("downloads"))).toBe("toast");
    expect(noticePlacement("game.stopped", undefined, on("library"))).toBe("toast");
    expect(noticePlacement("game.exitedNamed", { name: "1.21.1", code: 0 }, on("settings"))).toBe("toast");
    expect(noticePlacement("preparation.cancelRequested", undefined, on("downloads"))).toBe("toast");
  });

  it("leaves a crash of the instance Home shows to Home's crash card", () => {
    const crash = { name: "Pack starts", code: -1073741819, instanceId: "fixture-world" };
    expect(noticePlacement("game.crashed", crash, home)).toBe("page");
    // Anywhere else the toast is the only sign of the crash.
    expect(noticePlacement("game.crashed", crash, on("library"))).toBe("toast");
    expect(noticePlacement("game.crashed", crash, on("settings"))).toBe("toast");
    // Home's card does not name the game; another instance's crash keeps its named toast.
    expect(noticePlacement("game.crashed", { ...crash, instanceId: "fixture-other" }, home)).toBe("toast");
    expect(noticePlacement("game.crashed", crash, { page: "home" })).toBe("toast");
    expect(noticePlacement("game.crashed", { name: "1.21.1", code: 1 }, home)).toBe("toast");
  });

  it("leaves the patched LWJGL first-use notice of the instance Home shows to Home's card", () => {
    const started = { instanceId: "fixture-world", name: "Pack starts" };
    expect(noticePlacement("game.patchedLwjgl", started, home)).toBe("page");
    expect(noticePlacement("game.patchedLwjgl", started, on("library"))).toBe("toast");
    expect(noticePlacement("game.patchedLwjgl", { ...started, instanceId: "fixture-other" }, home)).toBe("toast");
    expect(noticePlacement("game.patchedLwjgl", { name: "1.21.1" }, home)).toBe("toast");
  });

  it("always shows other crashes and unrequested non-zero exits", () => {
    expect(noticePlacement("game.crashed", { name: "1.21.1", code: -1 }, on("library"))).toBe("toast");
    expect(noticePlacement("game.exited", { code: 137, requestedStop: false }, home)).toBe("toast");
  });

  it("preserves unrelated notices on all pages", () => {
    expect(noticePlacement("auth.required", undefined, home)).toBe("toast");
    expect(noticePlacement("instance.installed", undefined, on("library"))).toBe("toast");
  });
});
