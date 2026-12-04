// SPDX-License-Identifier: GPL-3.0-only
import type { TFunction } from "i18next";
import type { Instance } from "../../lib/launcher";
import { glyphLoader } from "../../components/InstanceGlyphs";

const LOADER_LABELS: Record<string, string> = {
  fabric: "Fabric",
  quilt: "Quilt",
  forge: "Forge",
  neoforge: "NeoForge",
  optifine: "OptiFine",
};

export function formatLoaderName(loader: string | null | undefined, t: TFunction): string {
  const family = glyphLoader(loader);
  if (family === "vanilla") return t("home:vanilla");
  if (family in LOADER_LABELS) return LOADER_LABELS[family];
  return loader?.trim() || "";
}

/**
 * The Minecraft version embedded in a version-directory id, when it has one:
 * "fabric-loader-0.16.9-1.21.1" and "1.21.1-OptiFine_HD_U_J1" both give
 * "1.21.1". Year-numbered releases ("26.2", "26.3-snapshot-9") count too; the
 * year range starts at 26 so NeoForge builds such as "neoforge-21.1.77" are
 * not mistaken for a game version. Null when no game version is present.
 */
export function minecraftBaseVersion(versionId: string): string | null {
  const match = versionId.match(
    /(?:^|[-_ ])(1\.\d+(?:\.\d+)?(?:-(?:pre|rc)\d+)?|(?:2[6-9]|3\d)\.\d+(?:\.\d+)?(?:-(?:snapshot|pre|rc)-\d+)?|\d{2}w\d{2}[a-z])(?=$|[-_ ])/i,
  );
  return match?.[1] ?? null;
}

export function instanceSummary(
  instance: Pick<Instance, "name" | "versionId" | "loader">,
  t: TFunction,
  /** The version read from the instance's profile, when known; it beats the folder name. */
  gameVersion?: string | null,
): string[] {
  const nameLower = instance.name.toLocaleLowerCase();
  const version = gameVersion?.trim() || minecraftBaseVersion(instance.versionId) || instance.versionId.trim();
  const loader = formatLoaderName(instance.loader, t);
  const tokens: string[] = [];
  if (version && !nameLower.includes(version.toLocaleLowerCase())) {
    tokens.push(version);
  }
  // A raw directory id kept as the version ("neoforge-21.1.77") already
  // names its loader; the line must not say it twice.
  const shown = [nameLower, ...tokens.map((token) => token.toLocaleLowerCase())];
  if (loader && !shown.some((text) => text.includes(loader.toLocaleLowerCase()))) {
    tokens.push(loader);
  }
  return tokens;
}

/**
 * What the Home picker shows for the current instance: its game version and
 * loader with the loader's version ("26.2 Fabric 0.19.3", "26.3 原版").
 */
export function instanceVersionLine(
  instance: Pick<Instance, "name" | "versionId" | "loader" | "loaderVersion">,
  t: TFunction,
  gameVersion?: string | null,
): string {
  const version = gameVersion?.trim() || minecraftBaseVersion(instance.versionId) || "";
  const loader = formatLoaderName(instance.loader, t);
  const loaderVersion = glyphLoader(instance.loader) !== "vanilla" ? instance.loaderVersion?.trim() ?? "" : "";
  const line = [version, loader, loaderVersion].filter(Boolean).join(" ");
  return line || instance.name;
}
