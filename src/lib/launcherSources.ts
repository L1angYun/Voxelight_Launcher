import { command, type Instance } from "./launcher";

/** Mirrors `LauncherSourceKind` in `src-tauri/src/adopt.rs`. */
export type LauncherSourceKind = "gameFolder" | "prism" | "multiMc" | "modrinth" | "curseforge";

export interface LauncherSource {
  path: string;
  kind: LauncherSourceKind;
  label: string;
  gameDataPath: string;
  gameVersion: string | null;
  loader: string | null;
  loaderVersion: string | null;
  versionCount: number;
  /** True only for a game folder with no entries at all. */
  empty: boolean;
  requiresVersion: boolean;
  importable: boolean;
  warnings: string[];
}

export interface LauncherSuggestion {
  source: LauncherSource;
  /** official, tlauncher, hmcl, hmclConfig, prism, modrinth or curseforge. */
  origin: string;
}

export interface LauncherImportResult {
  instance: Instance;
  copiedFiles: number;
  copiedBytes: number;
  warnings: string[];
}

export function listLauncherSources() {
  return command<LauncherSuggestion[]>("list_launcher_sources");
}

export function inspectLauncherSource(path: string) {
  return command<LauncherSource>("inspect_launcher_source", { path });
}

export function importLauncherInstance(args: {
  path: string;
  name?: string;
  gameVersion?: string;
  loader?: string;
  loaderVersion?: string;
}) {
  return command<LauncherImportResult>("import_launcher_instance", args);
}

export function dismissLauncherSuggestion(path: string) {
  return command<void>("dismiss_launcher_suggestion", { path });
}

export type LauncherLoader = "vanilla" | "fabric" | "quilt" | "forge" | "neoforge";

export const LAUNCHER_LOADERS: LauncherLoader[] = ["vanilla", "fabric", "quilt", "forge", "neoforge"];

/** Loader ids the backend accepts; anything else is asked to be picked again. */
export function isLauncherLoader(value: string | null | undefined): value is LauncherLoader {
  return LAUNCHERS.has((value ?? "").toLowerCase());
}

const LAUNCHERS = new Set<string>(LAUNCHER_LOADERS);

export function normaliseLauncherLoader(value: string | null | undefined): LauncherLoader {
  const lower = (value ?? "").toLowerCase();
  return isLauncherLoader(lower) ? lower : "vanilla";
}
