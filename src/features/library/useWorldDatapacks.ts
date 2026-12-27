import { useCallback, useEffect, useRef, useState } from "react";
import { useConfirm } from "../../components/ui/ConfirmDialog";
import { command, desktop } from "../../lib/launcher";
import { pickLauncherPaths } from "../../lib/nativePaths";
import { type LauncherError, normalizeError } from "../../lib/errors";

export interface WorldDatapack {
  fileName: string;
  name: string;
  isDirectory: boolean;
  enabled: boolean;
  sizeBytes: number;
  description?: string | null;
  packFormat?: number | null;
}

// A data pack import can finish while the player is on Downloads.
// Keep only unseen inspection warnings, scoped to the originating world.
const pendingWarnings = new Map<string, LauncherError>();
const openWorlds = new Map<string, (warning: LauncherError) => void>();

export function useWorldDatapacks(versionId: string, instanceId: string | undefined, worldFolder: string | null) {
  const confirm = useConfirm();
  const [datapacks, setDatapacks] = useState<WorldDatapack[]>([]);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState<LauncherError | null>(null);
  const [notice, setNotice] = useState("");
  const generation = useRef(0);
  const worldKey = JSON.stringify([versionId, instanceId, worldFolder]);

  const refresh = useCallback(async (previousError: LauncherError | null = null) => {
    if (!versionId || !worldFolder || !desktop) return;
    const request = ++generation.current;
    setBusy("list");
    setError(previousError);
    try {
      const next = await command<WorldDatapack[]>("list_world_datapacks", {
        versionId,
        instanceId,
        worldFolder,
      });
      if (request === generation.current) setDatapacks(next);
    } catch (cause) {
      if (request === generation.current) {
        setDatapacks([]);
        setError(previousError || normalizeError(cause));
      }
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [instanceId, versionId, worldFolder]);

  useEffect(() => {
    ++generation.current;
    setDatapacks([]);
    setBusy("");
    setError(null);
    setNotice("");
    if (!versionId || !worldFolder || !desktop) return;
    const showWarning = (warning: LauncherError) => void refresh(warning);
    openWorlds.set(worldKey, showWarning);
    void refresh(pendingWarnings.get(worldKey));
    return () => {
      ++generation.current;
      if (openWorlds.get(worldKey) === showWarning) openWorlds.delete(worldKey);
    };
  }, [refresh, versionId, worldFolder, worldKey]);

  useEffect(() => {
    if (error && pendingWarnings.get(worldKey) === error) pendingWarnings.delete(worldKey);
  }, [error, worldKey]);

  const importDatapacks = useCallback(async () => {
    if (!versionId || !worldFolder || !desktop || busy) return;
    let paths: string[] | null = null;
    try {
      paths = await pickLauncherPaths("datapack");
    } catch (cause) {
      setError(normalizeError(cause));
      return;
    }
    if (!paths?.length) return;
    const request = ++generation.current;
    setBusy("import");
    setError(null);
    setNotice("");
    try {
      await command<WorldDatapack[]>("import_world_datapacks", {
        versionId,
        instanceId,
        worldFolder,
        paths,
      });
      if (request !== generation.current) return;
      setNotice("datapacksImported");
      await refresh();
    } catch (cause) {
      const warning = normalizeError(cause);
      const needsInspection = Array.isArray(warning.params.imported) && warning.params.imported.length > 0;
      if (needsInspection) pendingWarnings.set(worldKey, warning);
      if (request === generation.current) await refresh(warning);
      else if (needsInspection) openWorlds.get(worldKey)?.(warning);
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, refresh, versionId, worldFolder, worldKey]);

  const toggleDatapack = useCallback(async (pack: WorldDatapack) => {
    if (!versionId || !worldFolder || !desktop || busy) return;
    const request = ++generation.current;
    setBusy(`toggle:${pack.fileName}`);
    setError(null);
    setNotice("");
    try {
      await command<WorldDatapack>("toggle_world_datapack", {
        versionId,
        instanceId,
        worldFolder,
        fileName: pack.fileName,
      });
      if (request !== generation.current) return;
      setNotice("datapackToggled");
      await refresh();
    } catch (cause) {
      if (request === generation.current) setError(normalizeError(cause));
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, refresh, versionId, worldFolder]);

  const deleteDatapack = useCallback(async (pack: WorldDatapack, confirmation: string) => {
    if (!versionId || !worldFolder || !desktop || busy
      || !await confirm(confirmation, { tone: "danger" })) return;
    const request = ++generation.current;
    setBusy(`delete:${pack.fileName}`);
    setError(null);
    setNotice("");
    try {
      await command("delete_world_datapack", {
        versionId,
        instanceId,
        worldFolder,
        fileName: pack.fileName,
      });
      if (request !== generation.current) return;
      setNotice("datapackDeleted");
      await refresh();
    } catch (cause) {
      if (request === generation.current) await refresh(normalizeError(cause));
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, confirm, instanceId, refresh, versionId, worldFolder]);

  const imported = error?.params.imported;
  return {
    datapacks, busy, error: error?.code ?? "", notice, refresh, importDatapacks, toggleDatapack, deleteDatapack,
    checkFiles: Array.isArray(imported) ? imported.join(", ") : "",
  };
}
