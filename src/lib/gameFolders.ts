import type { Config, Instance } from "./launcher";

/** Compare configured game-folder paths the way the backend stores them. */
export function sameGameFolderPath(left: string, right: string): boolean {
  const normalize = (value: string) =>
    value.trim().replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase();
  return normalize(left) === normalize(right);
}

/**
 * The library shows one game folder. Version folders carry their owning game
 * folder; legacy managed records have none and stay visible everywhere so no
 * existing instance disappears.
 */
export function instancesInGameFolder(instances: Instance[], gameDirectory: string): Instance[] {
  return instances.filter(
    (instance) => !instance.gameFolder || sameGameFolderPath(instance.gameFolder, gameDirectory),
  );
}

/** The instance Home shows: the selected one, else the first; none while the active folder's drive is missing. */
export function homeInstance(config: Config, instances: Instance[], selected: Instance | undefined): Instance | undefined {
  const active = (config.gameFolders ?? []).find((folder) => sameGameFolderPath(folder.path, config.gameDirectory));
  return active?.available === false ? undefined : selected ?? instances[0];
}

export interface GameFolderChoice {
  path: string;
  label: string;
}

/** Configured folders for the selector, with a readable label and no duplicates. */
export function gameFolderChoices(config: Config): GameFolderChoice[] {
  const choices: GameFolderChoice[] = [];
  for (const folder of config.gameFolders ?? []) {
    if (!folder.path || choices.some((choice) => sameGameFolderPath(choice.path, folder.path))) continue;
    // Most game folders are named ".minecraft"; name the folder that holds it too.
    const parts = folder.path.split(/[\\/]/).filter(Boolean);
    const last = parts.at(-1);
    const named = last && last.toLowerCase() === ".minecraft" && parts.length > 1 ? `${parts.at(-2)}/${last}` : last;
    const label = folder.label.trim() || named || folder.path;
    choices.push({ path: folder.path, label });
  }
  if (config.gameDirectory && !choices.some((choice) => sameGameFolderPath(choice.path, config.gameDirectory))) {
    choices.push({ path: config.gameDirectory, label: config.gameDirectory });
  }
  return choices;
}

/** The configured folder that holds `directory`, the closest one when folders nest. */
export function gameFolderHolding(config: Config, directory: string | undefined): string | undefined {
  const normalize = (value: string) =>
    `${value.trim().replace(/[\\/]+/g, "/").replace(/\/+$/, "").toLowerCase()}/`;
  if (!directory?.trim()) return undefined;
  const inside = normalize(directory);
  return gameFolderChoices(config).map((folder) => folder.path)
    .filter((path) => inside.startsWith(normalize(path)))
    .sort((left, right) => normalize(right).length - normalize(left).length)[0];
}

export function isLegacyManagedInstance(instance: Instance): boolean {
  return instance.kind !== "version";
}

/**
 * Launch preparation downloads a missing official base or client jar, so these
 * stored scan states repair themselves. Everything else needs a reinstall.
 */
export function instanceIssueBlocksLaunch(issue: string | null | undefined): boolean {
  return Boolean(issue) && issue !== "baseMissing" && issue !== "clientJarMissing";
}
