// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useState, useSyncExternalStore } from "react";
import { command, type Instance } from "./launcher";
import { baseGameVersion, looksLikeGameVersion } from "./instanceVersion";

type InstanceRef = Pick<Instance, "id" | "versionId">;

// One answer per folder serves Home and the picker until the launcher reads its
// instances again: a pack update replaces the profile and keeps the folder. The
// last answer stays on screen while a new one is read; a failed read is not kept.
const resolved = new Map<string, { version: string; revision: number }>();
const inFlight = new Map<string, Promise<string | null>>();
const watchers = new Set<() => void>();
let revision = 0;

/** The instances were read again, so their profiles may have changed. */
export function recheckInstanceGameVersions(): void {
  revision += 1;
  inFlight.clear();
  for (const watcher of watchers) watcher();
}

function watchRevision(watcher: () => void) {
  watchers.add(watcher);
  return () => { watchers.delete(watcher); };
}

export function useInstanceProfileRevision(): number {
  return useSyncExternalStore(watchRevision, () => revision);
}

const keyOf = (instance: InstanceRef) => `${instance.id}\u0000${instance.versionId}`;

/**
 * The real Minecraft version behind an instance, read from its version profile
 * (the same command Discover uses), for folders whose name does not say it,
 * such as a modpack folder named after the pack. Null when it cannot be read.
 */
export function resolveInstanceGameVersion(instance: InstanceRef): Promise<string | null> {
  const key = keyOf(instance);
  const known = resolved.get(key);
  if (known?.revision === revision) return Promise.resolve(known.version);
  let request = inFlight.get(key);
  if (!request) {
    const started = revision;
    request = command<{ gameVersion?: string | null }>("get_resource_context", { versionId: instance.versionId, instanceId: instance.id })
      .then((context) => context?.gameVersion?.trim() || null)
      .catch(() => null)
      .then((version) => {
        if (started !== revision) return version;
        if (version) resolved.set(key, { version, revision: started });
        inFlight.delete(key);
        return version;
      });
    inFlight.set(key, request);
  }
  return request;
}

export function useInstanceGameVersion(instance?: InstanceRef, enabled = true): string | null {
  const key = instance && enabled ? keyOf(instance) : "";
  const current = useInstanceProfileRevision();
  const [state, setState] = useState<{ key: string; version: string | null }>(() => ({ key, version: resolved.get(key)?.version ?? null }));
  useEffect(() => {
    if (!instance || !enabled) return;
    let live = true;
    void resolveInstanceGameVersion(instance).then((version) => {
      // A read that failed leaves the version already shown.
      if (live) setState((previous) => version || previous.key !== key ? { key, version: version ?? resolved.get(key)?.version ?? null } : previous);
    });
    return () => { live = false; };
    // The key covers every field the request reads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, current]);
  return state.key === key ? state.version : (resolved.get(key)?.version ?? null);
}

/**
 * The game version to show for an instance. A folder id that already names its
 * version ("1.21.1", "fabric-loader-0.16.9-1.21.1") shows at once with no
 * request. A folder named after a pack ("Fabulously Optimized") shows the
 * version read from its profile once known, never the pack name.
 */
export function useDisplayGameVersion(instance?: Pick<Instance, "id" | "versionId" | "loader">): string {
  const base = instance ? baseGameVersion(instance) : "";
  const named = !instance || looksLikeGameVersion(base);
  const resolvedVersion = useInstanceGameVersion(instance, !named);
  return named ? base : resolvedVersion ?? "";
}

/** Shows an instance's game version, with the raw folder id as its tooltip. */
export function GameVersion({ instance }: { instance: Pick<Instance, "id" | "versionId" | "loader"> }) {
  const version = useDisplayGameVersion(instance);
  return version ? <span title={instance.versionId}>{version}</span> : null;
}

/** Test seam: forget every resolved version. */
export function resetInstanceGameVersions(): void {
  resolved.clear();
  inFlight.clear();
}
