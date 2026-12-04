import { useLauncher } from "../../app/controller/LauncherProvider";
import { sameGameFolderPath } from "../../lib/gameFolders";
import { command, type Config } from "../../lib/launcher";
import type { LauncherSource } from "../../lib/launcherSources";

/**
 * Save a game folder found in another launcher. Home uses the same rules as the
 * Library: the saved config is the success point, so a later activation or
 * reload failure cannot leave the import dialog stuck open.
 */
export function useAddGameFolder() {
  const { config, reload, run, saveConfig } = useLauncher();
  return async function addGameFolder(source: LauncherSource, activate = false): Promise<boolean> {
    // Already in use: no save is needed, and the dialog may close.
    if (sameGameFolderPath(source.path, config.gameDirectory)) return true;
    // The save itself is the success point: once the folder is in the saved
    // config, a later activate or reload failure still closes the dialog (the
    // failure is reported as usual), because the folder is already listed.
    let folderSaved = false;
    const saved = await run("folder.add", async () => {
      const current = config.gameFolders.length
        ? config.gameFolders
        : [{ path: config.gameDirectory, label: "", active: true }];
      if (current.some((folder) => sameGameFolderPath(folder.path, source.path))) return true;
      await saveConfig(
        { ...config, gameFolders: [...current, { path: source.path, label: "", active: false }] },
        { preserveAppearance: true },
      );
      folderSaved = true;
      if (activate) {
        // From the empty Home the current folder has no instances. Make the
        // folder the user just added active so its instances appear instead of
        // leaving the same empty state on screen.
        await command<Config>("set_active_game_folder", { path: source.path });
      }
      await reload();
      return true;
    });
    // `run` reports a failed save (including a cancelled native confirmation)
    // as undefined. The dialog must stay open so the user can retry.
    return saved === true || folderSaved;
  };
}
