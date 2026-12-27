import { describe, expect, it } from "vitest";
import { matchesProjectFilters, instancesFitting, instancesFittingProject, projectTargetFit, type FittableInstance } from "./versionFits";
import type { ResourceVersion } from "./types";

const fabricProfile = "fabric-loader-0.16.9-1.21.1";
const forgeProfile = "1.20.1-forge-47.2.0";
const neoforgeProfile = "neoforge-21.1.77";
const quiltProfile = "quilt-loader-0.27.0-1.21.1";

function instance(
  id: string,
  versionId: string,
  gameVersion: string | undefined,
  loader: string | null | undefined,
  name = `Instance ${id}`,
): FittableInstance {
  return { id, name, versionId, gameVersion, loader };
}

function version(gameVersions: string[], loaders: string[]): ResourceVersion {
  return {
    id: "version-fixture",
    name: "Version fixture",
    versionNumber: "1.0",
    datePublished: "2026-01-01T00:00:00Z",
    gameVersions,
    loaders,
    compatible: true,
  };
}

describe("instancesFitting", () => {
  it("matches loader profiles by their resolved game version, not their profile id", () => {
    const fabric = instance("fabric", fabricProfile, "1.21.1", "fabric");
    const forge = instance("forge", forgeProfile, "1.20.1", "forge");
    const neo = instance("neo", neoforgeProfile, "1.21.1", "neoforge");
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [fabric, forge, neo], "mod")).toEqual([fabric]);
    expect(instancesFitting(version(["1.20.1"], ["forge"]), [fabric, forge, neo], "mod")).toEqual([forge]);
    expect(instancesFitting(version(["1.21.1"], ["neoforge"]), [fabric, forge, neo], "mod")).toEqual([neo]);
  });

  it("never uses the stored profile id as the game version", () => {
    const profileIdLooksLikeGame = instance("plain", "1.21.1", "1.20.1", "fabric");
    const resolvedLegacy = instance("legacy", fabricProfile, "1.21.1", "fabric");
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [profileIdLooksLikeGame], "mod")).toEqual([]);
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [resolvedLegacy], "mod")).toEqual([resolvedLegacy]);
  });

  it("does not fit an instance whose context could not be resolved", () => {
    const missing = instance("missing", "1.21.1", undefined, undefined);
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [missing], "mod")).toEqual([]);
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [missing], "resourcepack")).toEqual([]);
  });

  it("matches mod loaders case-insensitively", () => {
    const lower = instance("lower", fabricProfile, "1.21.1", "fabric");
    const upper = instance("upper", fabricProfile, "1.21.1", "FABRIC");
    const mixed = instance("mixed", quiltProfile, "1.21.1", "QuIlT");
    const otherLoader = instance("other-loader", forgeProfile, "1.21.1", "forge");
    expect(instancesFitting(version(["1.21.1"], ["FaBrIc"]), [lower, upper, otherLoader], "mod"))
      .toEqual([lower, upper]);
    expect(instancesFitting(version(["1.21.1"], ["quilt"]), [mixed], "mod"))
      .toEqual([mixed]);
  });

  it("ignores the loader for resource packs and shaders", () => {
    const vanilla = instance("vanilla", "1.21.1", "1.21.1", null);
    const forge = instance("forge", forgeProfile, "1.21.1", "forge");
    const pack = version(["1.21.1"], ["fabric"]);
    expect(instancesFitting(pack, [vanilla, forge], "resourcepack")).toEqual([vanilla, forge]);
    expect(instancesFitting(pack, [vanilla, forge], "shader")).toEqual([vanilla, forge]);
  });

  it("ignores the loader for data packs", () => {
    const vanilla = instance("vanilla", "1.21.1", "1.21.1", null);
    const quilt = instance("quilt", quiltProfile, "1.21.1", "quilt");
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [vanilla, quilt], "datapack"))
      .toEqual([vanilla, quilt]);
  });

  it("never fits a vanilla instance to a mod", () => {
    const vanilla = instance("vanilla", "1.21.1", "1.21.1", null);
    const emptyLoader = instance("empty", "1.21.1", "1.21.1", "");
    const fabric = instance("fabric", fabricProfile, "1.21.1", "fabric");
    expect(instancesFitting(version(["1.21.1"], ["fabric", "vanilla"]), [vanilla, emptyLoader, fabric], "mod"))
      .toEqual([fabric]);
    expect(instancesFitting(version(["1.21.1"], ["vanilla"]), [vanilla], "mod")).toEqual([]);
  });

  it("keeps Quilt and Fabric separate like the existing target planner", () => {
    const quilt = instance("quilt", quiltProfile, "1.21.1", "quilt");
    const fabric = instance("fabric", fabricProfile, "1.21.1", "fabric");
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [quilt, fabric], "mod")).toEqual([fabric]);
    expect(instancesFitting(version(["1.21.1"], ["quilt"]), [quilt, fabric], "mod")).toEqual([quilt]);
  });

  it("never fits a modpack to an existing instance", () => {
    const fabric = instance("fabric", fabricProfile, "1.21.1", "fabric");
    const vanilla = instance("vanilla", "1.21.1", "1.21.1", null);
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [fabric, vanilla], "modpack")).toEqual([]);
  });

  it("returns no instance when the launcher has none", () => {
    expect(instancesFitting(version(["1.21.1"], ["fabric"]), [], "mod")).toEqual([]);
  });
});

describe("instancesFittingProject", () => {
  it("matches mods by declared loaders and resolved game version", () => {
    const fabric = instance("fabric", fabricProfile, "1.21.1", "fabric");
    const neo = instance("neo", neoforgeProfile, "1.21.1", "neoforge");
    const forge = instance("forge", forgeProfile, "1.21.1", "forge");
    const vanilla = instance("vanilla", "1.21.1", "1.21.1", null);
    const oldFabric = instance("old", fabricProfile, "1.20.1", "fabric");

    expect(instancesFittingProject({
      project_type: "mod",
      versions: ["1.21.1"],
      loaders: ["fabric", "neoforge"],
    }, [fabric, neo, forge, vanilla, oldFabric])).toEqual([fabric, neo]);
  });

  it("falls back to Modrinth loader categories when explicit loaders are absent", () => {
    const fabric = instance("fabric", fabricProfile, "1.21.1", "fabric");
    const forge = instance("forge", forgeProfile, "1.21.1", "forge");

    expect(instancesFittingProject({
      project_type: "mod",
      versions: ["1.21.1"],
      categories: ["optimization", "fabric"],
    }, [fabric, forge])).toEqual([fabric]);
  });

  it("matches non-mod resources by game version regardless of loader", () => {
    const vanilla = instance("vanilla", "1.21.1", "1.21.1", null);
    const fabric = instance("fabric", fabricProfile, "1.21.1", "fabric");
    const unresolved = instance("missing", "1.21.1", undefined, undefined);

    expect(instancesFittingProject({
      project_type: "resourcepack",
      versions: ["1.21.1"],
      loaders: ["vanilla"],
    }, [vanilla, fabric, unresolved])).toEqual([vanilla, fabric]);
  });

  it("returns no instance for modpacks", () => {
    const fabric = instance("fabric", fabricProfile, "1.21.1", "fabric");
    expect(instancesFittingProject({
      project_type: "modpack",
      versions: ["1.21.1"],
      loaders: ["fabric"],
    }, [fabric])).toEqual([]);
  });
});

describe("projectTargetFit", () => {
  const mod = (versions: string[], loaders: string[]) => ({
    project_type: "mod", versions, loaders,
  });

  it("uses Aurora file pairs for the row and compatibility tooltip", () => {
    const paired = {
      ...mod(["1.20.4", "26.4.1"], ["fabric", "forge"]),
      loaders_by_version: { "1.20.4": ["fabric"], "26.4.1": ["forge"] },
    };
    expect(projectTargetFit(paired, "1.20.4", "forge")).toEqual({ state: "needsLoader", loader: "fabric" });
    expect(projectTargetFit(paired, "26.4.1", "forge")).toEqual({ state: "fits" });
    const fabric = instance("Aurora", fabricProfile, "1.20.4", "fabric");
    const forge = instance("Aurora Forge", forgeProfile, "1.20.4", "forge");
    expect(instancesFittingProject(paired, [fabric, forge])).toEqual([fabric]);
  });

  it("keeps Aurora index-only loaders neutral alongside verified client files", () => {
    const project = {
      ...mod(["1.20.4", "1.21.1"], ["fabric"]),
      loaders_by_version: { "1.20.4": ["fabric"] },
      indexed_loaders_by_version: { "1.20.4": ["forge"], "1.21.1": ["forge"] },
    };
    expect(projectTargetFit(project, "1.20.4", "fabric")).toEqual({ state: "fits" });
    expect(projectTargetFit(project, "1.20.4", "forge")).toEqual({ state: "unknown" });
    expect(projectTargetFit(project, "1.21.1", "forge")).toEqual({ state: "unknown" });
    expect(matchesProjectFilters(project, "1.20.4", "forge")).toBe(true);
    expect(matchesProjectFilters(project, undefined, "forge")).toBe(true);
  });

  it("keeps Aurora compatibility unknown for unpaired versions and loaders", () => {
    const ambiguous = mod(["1.20.4", "26.4.1"], ["fabric", "forge"]);
    const forge = instance("Aurora", forgeProfile, "1.20.4", "forge");
    expect(projectTargetFit(ambiguous, "1.20.4", "forge")).toEqual({ state: "unknown" });
    expect(instancesFittingProject(ambiguous, [forge])).toEqual([]);
    expect(instancesFittingProject(mod(["1.20.4"], []), [forge])).toEqual([]);
  });

  it("fits when the target's game version and loader are both declared", () => {
    expect(projectTargetFit(mod(["1.21.1"], ["fabric"]), "1.21.1", "fabric")).toEqual({ state: "fits" });
  });

  it("names the loader a vanilla target would need", () => {
    expect(projectTargetFit(mod(["1.21.1"], ["fabric", "neoforge"]), "1.21.1", null))
      .toEqual({ state: "needsLoader", loader: "fabric" });
    expect(projectTargetFit(mod(["1.21.1"], []), "1.21.1", "vanilla"))
      .toEqual({ state: "needsLoader", loader: null });
  });

  it("names the different loader a mod would need", () => {
    expect(projectTargetFit(mod(["1.21.1"], ["forge"]), "1.21.1", "fabric"))
      .toEqual({ state: "needsLoader", loader: "forge" });
  });

  it("does not assume a match when Aurora or the project has no loader information", () => {
    expect(projectTargetFit(mod(["1.21.1"], []), "1.21.1", "fabric")).toEqual({ state: "unknown" });
    expect(projectTargetFit(mod(["1.21.1"], ["forge"]), "1.21.1", undefined)).toEqual({ state: "unknown" });
  });

  it("does not claim a fit for a missing game version and stays unknown without a target", () => {
    expect(projectTargetFit(mod(["1.20.1"], ["fabric"]), "1.21.1", "fabric"))
      .toEqual({ state: "needsVersion", version: "1.21.1" });
    expect(projectTargetFit(mod(["1.21.1"], ["fabric"]), undefined, "fabric")).toEqual({ state: "unknown" });
  });

  it("still requires a declared game version when Aurora has no release versions", () => {
    expect(projectTargetFit(mod([], ["fabric"]), "1.21.1", "fabric"))
      .toEqual({ state: "needsVersion", version: "1.21.1" });
  });

  it("ignores the loader for resource packs and shaders", () => {
    const pack = { project_type: "resourcepack", versions: ["1.21.1"], loaders: ["vanilla"] };
    expect(projectTargetFit(pack, "1.21.1", null)).toEqual({ state: "fits" });
  });
});
