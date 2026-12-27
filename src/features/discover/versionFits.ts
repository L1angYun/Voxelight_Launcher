import type { ResourceProject } from "../../lib/launcher";
import type { ResourceVersion } from "./types";

export const MOD_LOADERS = ["fabric", "forge", "neoforge", "quilt"] as const;

/**
 * An instance with its game version and loader resolved through the backend's
 * `get_resource_context` command. `versionId` is only kept for diagnostics: it
 * is a version profile id (for example `fabric-loader-0.16.9-1.21.1`) and must
 * never be compared with a game version directly.
 */
export interface FittableInstance {
  id: string;
  name: string;
  versionId?: string;
  /** The vanilla game version the profile inherits from; absent if unresolved. */
  gameVersion?: string;
  /** The detected loader; absent, empty or `vanilla` means a vanilla profile. */
  loader?: string | null;
}

const normalized = (value: string) => value.trim().toLowerCase();

export function modLoader(value: string | null | undefined): typeof MOD_LOADERS[number] | "" {
  const loader = normalized(value ?? "");
  return MOD_LOADERS.find(name => name === loader) ?? "";
}

/**
 * Mirrors the target planner in `src-tauri/src/resource_targets.rs`: a version
 * fits when its game versions contain the instance's resolved game version
 * and, for mods, the instance's resolved loader is declared by the version.
 * Quilt is not aliased to Fabric there, so it is not aliased here either.
 * Resource packs, shaders and data packs ignore the loader. A modpack always
 * creates a new instance, so it never fits an existing one.
 */
export function instancesFitting(
  version: Pick<ResourceVersion, "gameVersions" | "loaders">,
  instances: readonly FittableInstance[],
  resourceType: string,
): FittableInstance[] {
  if (normalized(resourceType) === "modpack") return [];
  const isMod = normalized(resourceType) === "mod";
  const games = new Set(version.gameVersions.map(normalized));
  const loaders = new Set(version.loaders.map(normalized));
  return instances.filter((instance) => {
    // An unresolved context cannot be matched, like the backend's metadataMissing.
    const game = instance.gameVersion ? normalized(instance.gameVersion) : "";
    if (!game || !games.has(game)) return false;
    if (!isMod) return true;
    const loader = modLoader(instance.loader);
    if (!loader) return false;
    return loaders.has(loader);
  });
}

export function projectDeclaredLoaders(
  project: Pick<ResourceProject, "loaders" | "categories">,
): string[] {
  const raw = project.loaders?.length ? project.loaders : (project.categories ?? []);
  const out: string[] = [];
  for (const item of raw) {
    const value = modLoader(item);
    if (value && !out.includes(value)) out.push(value);
  }
  return out;
}

type ProjectSupport = Pick<ResourceProject, "project_type" | "versions" | "loaders" | "categories" | "loaders_by_version" | "indexed_loaders_by_version">;

export type ProjectTargetFit =
  | { state: "fits" }
  | { state: "needsLoader"; loader: string | null }
  | { state: "needsVersion"; version: string }
  | { state: "unknown" };

/**
 * One compatibility answer for a search row: the target's game version and
 * loader against the project's declared release versions. It mirrors the
 * target planner's two hard rules (a mod needs a mod loader, and the game
 * version must be declared) and also names a different declared loader so the
 * row can say "Needs Forge" instead of claiming the project fits Fabric.
 */
export function projectTargetFit(
  project: ProjectSupport,
  gameVersion: string | undefined,
  targetLoader: string | null | undefined,
): ProjectTargetFit {
  if (!gameVersion) return { state: "unknown" };
  const game = normalized(gameVersion);
  const version = project.versions.find(value => normalized(value) === game);
  if (!version) return { state: "needsVersion", version: gameVersion };
  if (normalized(project.project_type) !== "mod") return { state: "fits" };
  // An unresolved target loader is unknown, not vanilla: do not invent a loader requirement.
  if (targetLoader === undefined) return { state: "unknown" };
  const loader = modLoader(targetLoader);
  const pairs = project.loaders_by_version;
  const declared = pairs ? pairs[version] ?? [] : projectDeclaredLoaders(project);
  if (!loader) return { state: "needsLoader", loader: declared[0] ?? null };
  if (!declared.length) return { state: "unknown" };
  // A search index names a release without proving it is a client file.
  if (project.indexed_loaders_by_version?.[version]?.includes(loader)) return { state: "unknown" };
  if (!declared.includes(loader)) return { state: "needsLoader", loader: declared[0] };
  // Multiple versions and loaders in separate lists do not establish any one pair.
  if (!pairs && project.versions.length > 1 && declared.length > 1) return { state: "unknown" };
  return { state: "fits" };
}

/** Keep incomplete favorites visible, but exclude combinations the source rules out. */
export function matchesProjectFilters(project: ProjectSupport, gameVersion?: string, loader?: string): boolean {
  if (gameVersion) {
    const fit = projectTargetFit(project, gameVersion, loader);
    return fit.state === "fits" || fit.state === "unknown";
  }
  if (!loader) return true;
  const declared = projectDeclaredLoaders(project);
  return !declared.length || declared.includes(loader)
    || Object.values(project.indexed_loaders_by_version ?? {}).some(loaders => loaders.includes(loader));
}

/**
 * Estimate which existing instances fit a Discover search result project using
 * its declared game versions and (for mods) declared mod loaders.
 */
export function instancesFittingProject(
  project: ProjectSupport,
  instances: readonly FittableInstance[],
): FittableInstance[] {
  if (normalized(project.project_type) === "modpack") return [];
  return instances.filter(instance =>
    projectTargetFit(project, instance.gameVersion, instance.loader).state === "fits");
}
