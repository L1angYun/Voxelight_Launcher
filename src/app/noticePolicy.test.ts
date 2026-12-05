// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { noticeVisible } from "./noticePolicy";

describe("noticeVisible", () => {
  it("suppresses launch, stop, cancel, and normal/requested exit notices on Home", () => {
    expect(noticeVisible("game.launched", undefined, "home")).toBe(false);
    expect(noticeVisible("game.launchedNamed", { name: "1.21.1" }, "home")).toBe(false);
    expect(noticeVisible("game.stopped", undefined, "home")).toBe(false);
    expect(noticeVisible("game.exited", { code: 0 }, "home")).toBe(false);
    expect(noticeVisible("game.exitedNamed", { name: "1.21.1", code: 0 }, "home")).toBe(false);
    expect(noticeVisible("game.exitedNamed", { name: "1.21.1", code: 1, requestedStop: true }, "home")).toBe(false);
    expect(noticeVisible("game.exited", { code: "—" }, "home")).toBe(false);
    // The home launch console shows the cancellation in place.
    expect(noticeVisible("preparation.cancelRequested", undefined, "home")).toBe(false);
  });

  it("shows launch, normal exit, stop, and cancel notices on non-home pages", () => {
    expect(noticeVisible("game.launched", undefined, "library")).toBe(true);
    expect(noticeVisible("game.launchedNamed", { name: "1.21.1" }, "downloads")).toBe(true);
    expect(noticeVisible("game.stopped", undefined, "library")).toBe(true);
    expect(noticeVisible("game.exitedNamed", { name: "1.21.1", code: 0 }, "settings")).toBe(true);
    expect(noticeVisible("preparation.cancelRequested", undefined, "downloads")).toBe(true);
  });

  it("always shows crashes and unrequested non-zero exits on every page", () => {
    expect(noticeVisible("game.crashed", { name: "1.21.1", code: 1 }, "home")).toBe(true);
    expect(noticeVisible("game.crashed", { name: "1.21.1", code: -1 }, "library")).toBe(true);
    expect(noticeVisible("game.exited", { code: 137, requestedStop: false }, "home")).toBe(true);
  });

  it("preserves unrelated notices on all pages", () => {
    expect(noticeVisible("auth.required", undefined, "home")).toBe(true);
    expect(noticeVisible("instance.installed", undefined, "library")).toBe(true);
  });
});
