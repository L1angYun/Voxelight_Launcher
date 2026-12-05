import { describe, expect, it } from "vitest";
import type { Instance } from "../../lib/launcher";
import {
  INSTANCE_OVERRIDES,
  instanceHasOverride,
  instanceOverrideCount,
  instanceOverrides,
} from "./instanceOverrides";

const base: Instance = {
  id: "fixture",
  name: "Fixture",
  versionId: "1.21.1",
  gameDirectory: "C:\\Fixture",
  createdAt: "2026-01-01T00:00:00Z",
  category: "",
  notes: "",
  totalPlayTime: 0,
  loader: "fabric",
  loaderVersion: "0.16.9",
};

describe("instance overrides", () => {
  it("reports no override for an instance that inherits every runtime default", () => {
    expect(instanceOverrides(base)).toEqual([]);
    expect(instanceOverrideCount(base)).toBe(0);
    expect(INSTANCE_OVERRIDES.every((override) => !instanceHasOverride(base, override))).toBe(true);
  });

  it.each([
    ["memory", { maxMemoryMb: 6144 }],
    ["memory", { memoryMode: "auto" as const }],
    ["memory", { minMemoryMb: 1024 }],
    ["java", { javaPath: "C:\\Java\\bin\\java.exe" }],
    ["java", { jvmArguments: "-XX:+UseG1GC" }],
    ["window", { screenWidth: 1920 }],
    ["window", { screenHeight: 1080 }],
  ] as const)("recognises a %s override from %o", (override, patch) => {
    const instance = { ...base, ...patch };
    expect(instanceHasOverride(instance, override)).toBe(true);
    expect(instanceOverrides(instance)).toContain(override);
  });

  it("keeps the Settings order and counts each group once", () => {
    const instance = {
      ...base,
      memoryMode: "manual" as const,
      maxMemoryMb: 6144,
      javaPath: "C:\\Java\\bin\\java.exe",
      screenWidth: 1920,
      screenHeight: 1080,
    };
    expect(instanceOverrides(instance)).toEqual(["memory", "java", "window"]);
    expect(instanceOverrideCount(instance)).toBe(3);
  });
});
