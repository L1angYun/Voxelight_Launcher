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

export function useWorldDatapacks(versionId: string, instanceId: string | undefined, worldFolder: string | null) {
  const confirm = useConfirm();
  const [datapacks, setDatapacks] = useState<WorldDatapack[]>([]);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState<LauncherError | null>(null);
  const [notice, setNotice] = useState("");
  const generation = useRef(0);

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
    if (versionId && worldFolder && desktop) void refresh();
    return () => {
      ++generation.current;
    };
  }, [refresh, versionId, worldFolder]);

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
      if (request === generation.current) await refresh(normalizeError(cause));
    } finally {
      if (request === generation.current) setBusy("");
    }
  }, [busy, instanceId, refresh, versionId, worldFolder]);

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
