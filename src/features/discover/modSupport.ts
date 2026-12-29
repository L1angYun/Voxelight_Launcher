import type { ResourceProject } from "../../lib/launcher";
import { compareVersionIds } from "../../lib/versionCatalog";
import type { ModSupportRow } from "./types";
import { MOD_LOADERS, projectDeclaredLoaders } from "./versionFits";

// Search metadata may mix game ids with file tags. Exclude known tags without
// imposing a release-only pattern on snapshots, old ids or future versions.
const loaderTags = new Set<string>([...MOD_LOADERS, "babric", "liteloader", "rift", "iris", "optifine", "vanilla"]);
const javaTag = /^java(?:[\s_-]*\d+(?:\.\d+)*\+?)?$/i;
const sideTag = /^(?:(?:client|server)(?:[\s_-]*(?:side|only))?|client\s*(?:and|&|\/)\s*server)$/i;
const metadata = (value: string) => javaTag.test(value) || sideTag.test(value);
const normalized = (value: string) => value.trim().toLowerCase();

// There is no common release date across naming schemes in the support data.
function versionGroup(id: string) {
  if (/^\d+\.\d+/.test(id)) return 0;
  if (/^\d{2}w\d{2}/i.test(id)) return 1;
  if (/^(?:rd-|inf-|[cab]\d)/i.test(id)) return 2;
  return 3;
}

/** Union declarations only within the same game id, including across pages. */
export function mergeSupportRows(rows: readonly ModSupportRow[]): ModSupportRow[] {
  const versions = new Map<string, ModSupportRow>();
  for (const row of rows) {
    const gameVersion = row.gameVersion.trim();
    const key = gameVersion.toLowerCase();
    if (!key || metadata(key) || loaderTags.has(key)) continue;
    let entry = versions.get(key);
    if (!entry) {
      entry = { gameVersion, loaders: [] };
      versions.set(key, entry);
    }
    for (const raw of row.loaders) {
      const loader = normalized(raw);
      if (loader && !metadata(loader) && !entry.loaders.includes(loader)) entry.loaders.push(loader);
    }
  }
  return [...versions.values()].sort((a, b) =>
    versionGroup(a.gameVersion) - versionGroup(b.gameVersion) || compareVersionIds(b.gameVersion, a.gameVersion));
}

/** Search indexes (especially CurseForge's latest files) may omit a version the
 * user just chose. Add the observed file pairs to this session's saved copy. */
export function withModSupport(project: ResourceProject, rows: readonly ModSupportRow[]): ResourceProject {
  const prior = Object.entries(project.loaders_by_version ?? {})
    .map(([gameVersion, loaders]) => ({ gameVersion, loaders }));
  const combined = mergeSupportRows([...prior, ...rows]);
  const pairs = new Map(combined.map(row => [row.gameVersion, row.loaders]));
  // A pair found in an actual file is no longer index-only.
  const confirmed = new Map(rows.map(row => [row.gameVersion, row.loaders]));
  const indexed = Object.entries(project.indexed_loaders_by_version ?? {}).map(([game, loaders]) =>
    [game, loaders.filter(loader => !confirmed.get(game)?.includes(loader))] as const);
  return {
    ...project,
    versions: [...new Set([...project.versions, ...pairs.keys()])],
    loaders: [...new Set([...projectDeclaredLoaders(project), ...combined.flatMap(row => row.loaders)])],
    loaders_by_version: Object.fromEntries(pairs),
    indexed_loaders_by_version: Object.fromEntries(indexed),
  };
}

export function supportPreview(versions: readonly string[]): string[] {
  return mergeSupportRows(versions.map(gameVersion => ({ gameVersion, loaders: [] }))).map(row => row.gameVersion);
}

export function filterSupportRows(rows: readonly ModSupportRow[], query: string, loader: string): ModSupportRow[] {
  const keyword = normalized(query);
  const selected = normalized(loader);
  return rows.filter(row =>
    normalized(row.gameVersion).includes(keyword) && (!selected || row.loaders.some(value => normalized(value) === selected)));
}
