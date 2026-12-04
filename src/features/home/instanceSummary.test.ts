// SPDX-License-Identifier: GPL-3.0-only
import type { TFunction } from "i18next";
import { describe, expect, it } from "vitest";
import { createLauncherI18n } from "../../i18n";
import { instanceSummary, instanceVersionLine } from "./instanceSummary";

describe("instanceSummary", () => {
  it("drops version tokens already contained in the instance name and formats proper loader names", async () => {
    const i18n = createLauncherI18n("zh-CN", "zh-CN");
    await i18n.initPromise;

    expect(instanceSummary({ name: "26.3", versionId: "26.3", loader: "vanilla" }, i18n.t)).toEqual(["原版"]);
    expect(instanceSummary({ name: "26.2-fabric-0.19.3", versionId: "26.2-fabric-0.19.3", loader: "fabric" }, i18n.t)).toEqual([]);
    expect(instanceSummary({ name: "合成测试世界", versionId: "1.21.1", loader: "fabric" }, i18n.t)).toEqual(["1.21.1", "Fabric"]);
    expect(instanceSummary({ name: "Pack 1.20.1", versionId: "1.20.1", loader: "neoforge" }, i18n.t)).toEqual(["NeoForge"]);
    expect(instanceSummary({ name: "Custom", versionId: "1.21.1", loader: "optifine" }, i18n.t)).toEqual(["1.21.1", "OptiFine"]);
  });

  it("handles English vanilla naming and case-insensitive substring matching", async () => {
    const i18n = createLauncherI18n("en-US", "en-US");
    await i18n.initPromise;

    expect(instanceSummary({ name: "Alpine 1.21.1", versionId: "1.21.1", loader: "vanilla" }, i18n.t)).toEqual(["Vanilla"]);
    expect(instanceSummary({ name: "Quilt 1.21", versionId: "1.21.1", loader: "quilt" }, i18n.t)).toEqual(["1.21.1"]);
    expect(instanceSummary({ name: "My Server", versionId: "1.20.4", loader: "forge" }, i18n.t)).toEqual(["1.20.4", "Forge"]);
  });
});

describe("instanceVersionLine", () => {
  const t = ((key: string) => (key === "home:vanilla" ? "原版" : key)) as unknown as TFunction;
  it("prefers the version read from the profile over a folder name that does not carry one", () => {
    const pack = { name: "Fabulously Optimized", versionId: "Fabulously Optimized", loader: "fabric", loaderVersion: "0.19.3" };
    expect(instanceVersionLine(pack, t, "26.2")).toBe("26.2 Fabric 0.19.3");
    expect(instanceVersionLine(pack, t, null)).toBe("Fabric 0.19.3");
    expect(instanceSummary(pack, t, "26.2")).toEqual(["26.2", "Fabric"]);
  });
  it("reads year-numbered and classic versions from the folder and says vanilla plainly", () => {
    expect(instanceVersionLine({ name: "26.2-fabric-0.19.3", versionId: "26.2-fabric-0.19.3", loader: "fabric", loaderVersion: "0.19.3" }, t)).toBe("26.2 Fabric 0.19.3");
    expect(instanceVersionLine({ name: "26.3", versionId: "26.3", loader: "", loaderVersion: "" }, t)).toBe("26.3 原版");
  });
});
