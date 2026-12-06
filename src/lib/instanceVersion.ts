// SPDX-License-Identifier: GPL-3.0-only
import type { Instance } from "./launcher";
import { loaderFamily, loaderFamilyForVersionDirectory } from "./instanceLoader";

/**
 * The vanilla version under a loader profile id, when the id records one.
 * The raw directory id is an internal identifier: the UI shows this clean
 * version and keeps the full id in a `title`.
 */
export function baseGameVersion(instance: Pick<Instance, "versionId" | "loader">): string {
  const id = instance.versionId.trim();
  const family = instance.loader ? loaderFamily(instance.loader) : loaderFamilyForVersionDirectory(id);
  if (family === "fabric" || family === "quilt") {
    const match = /^(?:fabric|quilt)-loader-[^-]+-(.+)$/i.exec(id);
    if (match) return match[1];
  }
  if (family === "forge") {
    const match = /^(.+)-forge-/i.exec(id);
    if (match) return match[1];
  }
  if (family === "neoforge") {
    const match = /^neoforge-(.+)$/i.exec(id);
    if (match && match[1].startsWith("1.")) return match[1];
  }
  // OptiFine appends its build to the game version ("1.21.1-OptiFine_HD_U_J1").
  // Strip it for any loader, because OptiFine profiles can also be shared with
  // Forge or a plain vanilla profile.
  const optifine = /^(.+?)[-_]optifine(?:[-_].*)?$/i.exec(id);
  if (optifine) return optifine[1];
  const suffix = /^(?:fabric|quilt)-loader-[^-]+-(.+)$/i.exec(id);
  return suffix ? suffix[1] : id;
}
