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

export function instanceSummary(
  instance: Pick<Instance, "name" | "versionId" | "loader">,
  t: TFunction,
): string[] {
  const nameLower = instance.name.toLocaleLowerCase();
  const version = instance.versionId.trim();
  const loader = formatLoaderName(instance.loader, t);
  const tokens: string[] = [];
  if (version && !nameLower.includes(version.toLocaleLowerCase())) {
    tokens.push(version);
  }
  if (loader && !nameLower.includes(loader.toLocaleLowerCase())) {
    tokens.push(loader);
  }
  return tokens;
}
