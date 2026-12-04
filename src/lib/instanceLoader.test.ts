// SPDX-License-Identifier: GPL-3.0-only
import { describe, expect, it } from "vitest";
import { loaderFamily, loaderFamilyForVersionDirectory } from "./instanceLoader";

describe("loaderFamily", () => {
  it.each([
    [undefined, "vanilla"],
    [null, "vanilla"],
    ["", "vanilla"],
    ["   ", "vanilla"],
    ["VANILLA", "vanilla"],
    ["none", "vanilla"],
    ["Fabric", "fabric"],
    [" QUILT ", "quilt"],
    ["Forge", "forge"],
    ["NeoForge", "neoforge"],
    ["OptiFine", "optifine"],
    ["liteloader", "unknown"],
    ["unknown", "unknown"],
    ["fabric-loader-0.19.3-26.2", "fabric"],
    ["26.2-fabric-0.19.3", "fabric"],
    ["1.21.1-forge-47.2.0", "forge"],
    ["neoforge-21.1.77", "neoforge"],
  ])("classifies %s as %s", (loader, expected) => {
    expect(loaderFamily(loader)).toBe(expected);
  });
});

describe("loaderFamilyForVersionDirectory", () => {
  it.each([
    ["1.21.1", "vanilla"],
    ["26.2", "vanilla"],
    ["fabric-loader-0.16.10-1.21.1", "fabric"],
    ["FABRIC-LOADER-0.16.10-1.21.1", "fabric"],
    ["26.2-fabric-0.19.3", "fabric"],
    ["26.2-FABRIC-0.19.3", "fabric"],
    ["quilt-loader-0.26.4-1.21.1", "quilt"],
    ["1.21.1-quilt-0.26.4", "quilt"],
    ["1.20.1-forge-47.2.0", "forge"],
    ["forge-1.20.1-47.2.0", "forge"],
    ["1.21.1-FORGE-52.0.0", "forge"],
    ["neoforge-21.1.77", "neoforge"],
    ["1.21.1-NeoForge-21.1.77", "neoforge"],
    ["1.20.4-OptiFine_HD_U_I7", "optifine"],
    ["1.20.4-optifine-1.0", "optifine"],
    ["1.20.4-OPTIFINE_HD_U_I7", "optifine"],
    ["fabric-1.21.1", "vanilla"],
    ["quilt-1.21.1", "vanilla"],
    ["1.20.4-notoptifine_HD_U_I7", "vanilla"],
  ])("classifies folder %s as %s", (versionId, expected) => {
    expect(loaderFamilyForVersionDirectory(versionId)).toBe(expected);
  });
});
