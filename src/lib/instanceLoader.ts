// SPDX-License-Identifier: GPL-3.0-only
export type LoaderFamily = "vanilla" | "fabric" | "quilt" | "forge" | "neoforge" | "optifine" | "unknown";

/** Match loader tokens used in version-directory IDs, including other launchers' profiles. */
function loaderInVersionId(id: string): LoaderFamily | undefined {
  if (/^fabric-loader-|-fabric-/.test(id)) return "fabric";
  if (/^quilt-loader-|-quilt-/.test(id)) return "quilt";
  if (/^neoforge-|-neoforge-/.test(id)) return "neoforge";
  if (/^forge-|-forge-/.test(id)) return "forge";
  if (/(?:^|-)optifine[-_]/.test(id)) return "optifine";
  return undefined;
}

export function loaderFamily(loader: string | null | undefined): LoaderFamily {
  const normalized = loader?.trim().toLowerCase();
  switch (normalized) {
    case undefined:
    case "":
    case "vanilla":
    case "none":
      return "vanilla";
    case "fabric":
    case "quilt":
    case "forge":
    case "neoforge":
    case "optifine":
      return normalized;
    default:
      return loaderInVersionId(normalized) ?? "unknown";
  }
}

export function loaderFamilyForVersionDirectory(versionId: string): LoaderFamily {
  return loaderInVersionId(versionId.trim().toLowerCase()) ?? "vanilla";
}
