import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Folder, FolderOpen, Plus, RefreshCw, Trash2 } from "lucide-react";
import { Button } from "../../components/ui/Button";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { ICON } from "../../design/icons";
import { command, type GameFolder } from "../../lib/launcher";
import { sameGameFolderPath } from "../../lib/gameFolders";
import type { LauncherSource } from "../../lib/launcherSources";
import { errorText } from "../../lib/formatters";
import { LauncherImportDialog, LauncherSuggestionList, useLauncherSuggestions } from "../library/LauncherSources";
import type { SettingsSectionProps } from "./types";

export function GameSettings({ config, onChange, onError, onNotice, onReload }: SettingsSectionProps) {
  const { t } = useTranslation();
  const folders: GameFolder[] =
    config.gameFolders.length > 0
      ? config.gameFolders
      : [{ path: config.gameDirectory, label: "", active: true }];
  const suggestions = useLauncherSuggestions(true);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [initialSource, setInitialSource] = useState<LauncherSource | null>(null);
  // A configured folder is no longer a suggestion, even while the settings
  // draft has not been saved yet.
  const visibleSuggestions = suggestions.items.filter(
    (item) => !folders.some((folder) => sameGameFolderPath(folder.path, item.source.path)),
  );

  function apply(next: GameFolder[], activePath?: string) {
    const active =
      activePath ??
      next.find((folder) => folder.active)?.path ??
      next[0]?.path ??
      "";
    onChange({
      ...config,
      gameFolders: next.map((folder) => ({
        ...folder,
        active: sameGameFolderPath(folder.path, active),
      })),
      gameDirectory: active,
    });
  }

  function addSource(source: LauncherSource) {
    if (folders.some((folder) => sameGameFolderPath(folder.path, source.path))) return;
    apply([...folders, { path: source.path, label: "", active: false }]);
  }

  async function openFolder(path: string) {
    try {
      await command("open_game_folder", { path });
    } catch (cause) {
      onError(cause);
    }
  }

  return (
    <div className="vx-settings-section">
      <header><h2>{t("settings:section.game")}</h2><p>{t("settings:gameDescription")}</p></header>
      <section className="vx-settings-group">
        <div data-settings-target="game-directory">
          <span className="vx-settings-group__label">{t("settings:fields.gameDirectory")}</span>
          <p className="vx-muted">{t("settings:game.foldersDescription")}</p>
          <ul className="vx-game-folders">
            {folders.map((folder) => (
              <li key={folder.path} className="vx-game-folders__row" data-active={folder.active || undefined}>
                <label className="vx-game-folders__active">
                  <input
                    type="radio"
                    name="active-game-folder"
                    checked={folder.active}
                    onChange={() => apply(folders, folder.path)}
                    aria-label={t("settings:game.makeActive", { name: folder.label || folder.path })}
                  />
                  <span>{t("settings:game.active")}</span>
                </label>
                <div className="vx-game-folders__fields">
                  <input
                    aria-label={t("settings:game.folderLabel")}
                    value={folder.label}
                    maxLength={60}
                    placeholder={folder.path}
                    onChange={(event) =>
                      apply(
                        folders.map((candidate) =>
                          sameGameFolderPath(candidate.path, folder.path)
                            ? { ...candidate, label: event.target.value }
                            : candidate,
                        ),
                      )
                    }
                  />
                  <small title={folder.path}>{folder.path}</small>
                </div>
                <div className="vx-game-folders__actions">
                  <Button
                    variant="ghost"
                    size="sm"
                    icon={<FolderOpen size={15} />}
                    aria-label={t("settings:game.openFolder", { name: folder.label || folder.path })}
                    onClick={() => void openFolder(folder.path)}
                  />
                  <Button
                    variant="ghost"
                    size="sm"
                    icon={<Trash2 size={15} />}
                    disabled={folders.length <= 1}
                    title={folders.length <= 1 ? t("settings:game.lastFolder") : undefined}
                    aria-label={t("settings:game.removeFolder", { name: folder.label || folder.path })}
                    onClick={() => {
                      if (folders.length <= 1) return;
                      const next = folders.filter((candidate) => !sameGameFolderPath(candidate.path, folder.path));
                      apply(next, folder.active ? next[0]?.path : undefined);
                    }}
                  />
                </div>
              </li>
            ))}
          </ul>
          <p className="vx-muted">{t("settings:game.lastFolderHint")}</p>
          <div className="vx-action-row">
            <Button
              variant="secondary"
              icon={<Plus size={ICON.sm} />}
              onClick={() => {
                setInitialSource(null);
                setDialogOpen(true);
              }}
            >
              {t("settings:game.addFolder")}
            </Button>
          </div>
          <p className="vx-muted">{t("settings:game.addFolderHint")}</p>
        </div>
        <div data-settings-target="launcher-sources" className="vx-launcher-sources-group">
          <div className="vx-launcher-sources-group__heading">
            <h3 ref={headingRef} tabIndex={-1}>{t("settings:game.foundOnPc")}</h3>
            <Button variant="ghost" size="sm" icon={<RefreshCw size={ICON.sm} />} onClick={() => void suggestions.refresh()}>
              {t("settings:game.rescanSources")}
            </Button>
          </div>
          <p className="vx-muted">{t("settings:game.foundOnPcDescription")}</p>
          <LoadingStatus active={suggestions.loading}>{t("settings:game.scanningSources")}</LoadingStatus>
          {suggestions.error ? (
            <p className="vx-settings-error" role="alert">
              {errorText(suggestions.error.code, t, suggestions.error.params)}
            </p>
          ) : null}
          {visibleSuggestions.length ? (
            <LauncherSuggestionList
              suggestions={visibleSuggestions}
              onAdd={addSource}
              onImport={(source) => {
                setInitialSource(source);
                setDialogOpen(true);
              }}
              onDismiss={(path) => void suggestions.dismiss(path)}
              fallbackFocus={headingRef}
            />
          ) : !suggestions.loading ? (
            <p className="vx-muted">{t("settings:game.noSourcesFound")}</p>
          ) : null}
        </div>
        <label className="vx-settings-check" data-settings-target="game-version-isolation">
          <input type="checkbox" aria-label={t("settings:fields.versionIsolation")} checked={config.versionIsolation} onChange={(event) => onChange({ ...config, versionIsolation: event.target.checked })} />
          <span>{t("settings:fields.versionIsolation")}<small>{t("settings:game.isolationDescription")}</small></span>
        </label>
        <div className="vx-settings-fields">
          <label data-settings-target="game-window-width">
            {t("settings:fields.screenWidth")}
            <input aria-label={t("settings:fields.screenWidth")} type="number" min={320} max={16384} value={config.screenWidth} onChange={(event) => onChange({ ...config, screenWidth: Number(event.target.value) })} />
          </label>
          <label data-settings-target="game-window-height">
            {t("settings:fields.screenHeight")}
            <input aria-label={t("settings:fields.screenHeight")} type="number" min={240} max={16384} value={config.screenHeight} onChange={(event) => onChange({ ...config, screenHeight: Number(event.target.value) })} />
          </label>
        </div>
        <p className="vx-muted"><Folder size={14} aria-hidden="true" /> {t("settings:game.sharedFilesHint")}</p>
      </section>
      <LauncherImportDialog
        open={dialogOpen}
        onOpenChange={setDialogOpen}
        autoPick={!initialSource}
        initialSource={initialSource}
        configuredFolders={folders.map((folder) => folder.path)}
        activeFolder={config.gameDirectory}
        onAddGameFolder={addSource}
        onImported={async () => {
          await onReload?.();
          onNotice("launcherImported");
        }}
      />
    </div>
  );
}
