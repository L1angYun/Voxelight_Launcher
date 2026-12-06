import { useTranslation } from "react-i18next";
import { ArrowUpRight, FolderOpen } from "lucide-react";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { InstanceIcon } from "../../components/InstanceIcon";
import { ListRow } from "../../components/ui/ListRow";
import { ICON } from "../../design/icons";
import { instanceOverrides, type InstanceOverride } from "../library/instanceOverrides";
import { SettingsFieldError } from "./FieldFeedback";
import type { SettingsSectionProps } from "./types";

const OVERRIDE_LABEL: Record<InstanceOverride, string> = {
  memory: "settings:override.memory",
  java: "settings:override.java",
  window: "settings:override.window",
};

/** The app's instance handler takes the drawer tab; Settings types it with one argument. */
type OpenInstanceSettings = (instanceId: string, tab?: "settings") => void;

/**
 * Pass the Settings tab only when the host's handler declares it; a one
 * argument host still opens the instance overview.
 */
function openSettingsTab(
  open: SettingsSectionProps["onOpenInstance"],
  instanceId: string,
): void {
  if (!open) return;
  if (open.length >= 2) (open as OpenInstanceSettings)(instanceId, "settings");
  else open(instanceId);
}

/**
 * Settings › Game in the PCL model: folders are managed in Library, so this
 * section only owns launch defaults and the instances that override them.
 */
export function GameSettings({
  config,
  onChange,
  instances = [],
  scopeName,
  onOpenLibrary,
  onOpenInstance,
}: SettingsSectionProps) {
  const { t } = useTranslation();
  const overriders = instances
    .filter((instance) => !instance.hidden)
    .map((instance) => ({ instance, overrides: instanceOverrides(instance) }))
    .filter((entry) => entry.overrides.length > 0);

  return (
    <div className="vx-settings-section">
      <header><h2>{t("settings:section.game")}</h2><p>{t("settings:gameDescription")}</p></header>

      <div className="vx-settings-folder-band" data-settings-target="game-folders">
        <div className="vx-settings-folder-line">
          <FolderOpen size={ICON.md} aria-hidden="true" />
          <p>
            {scopeName
              ? t("settings:game.foldersInLibraryScope", { name: scopeName })
              : t("settings:game.foldersInLibrary")}
          </p>
          <Button
            variant="ghost"
            size="sm"
            data-settings-primary=""
            onClick={() => onOpenLibrary?.()}
          >
            {t("settings:game.openLibrary")}
          </Button>
        </div>
      </div>

      <section className="vx-settings-group">
        <h3>{t("settings:game.launchDefaults")}</h3>
        <label className="vx-settings-check" data-settings-target="game-version-isolation">
          <input type="checkbox" aria-label={t("settings:fields.versionIsolation")} checked={config.versionIsolation} onChange={(event) => onChange({ ...config, versionIsolation: event.target.checked })} />
          <span>{t("settings:fields.versionIsolation")}<small>{t("settings:game.isolationDescription")}</small></span>
        </label>
        <div className="vx-settings-fields">
          <label data-settings-target="game-window-width">
            {t("settings:fields.screenWidth")}
            <input aria-label={t("settings:fields.screenWidth")} type="number" min={320} max={16384} value={config.screenWidth} onChange={(event) => onChange({ ...config, screenWidth: Number(event.target.value) })} />
            <SettingsFieldError target="game-window-width" />
          </label>
          <label data-settings-target="game-window-height">
            {t("settings:fields.screenHeight")}
            <input aria-label={t("settings:fields.screenHeight")} type="number" min={240} max={16384} value={config.screenHeight} onChange={(event) => onChange({ ...config, screenHeight: Number(event.target.value) })} />
            <SettingsFieldError target="game-window-height" />
          </label>
        </div>
      </section>

      <section className="vx-settings-group" data-settings-target="game-overrides">
        <h3>{t("settings:overrides")}</h3>
        {overriders.length ? (
          <ul className="vx-settings-overrides">
            {overriders.map(({ instance, overrides }) => (
              <ListRow
                key={instance.id}
                as="li"
                divider={false}
                leading={<InstanceIcon instance={instance} />}
                title={instance.name}
                meta={
                  <span className="vx-settings-override-badges">
                    {overrides.map((override) => (
                      <Badge key={override} variant="outline">{t(OVERRIDE_LABEL[override])}</Badge>
                    ))}
                  </span>
                }
                actions={
                  <Button
                    variant="ghost"
                    size="sm"
                    icon={<ArrowUpRight size={ICON.sm} />}
                    aria-label={t("settings:openInstance", { name: instance.name })}
                    title={instance.name}
                    data-settings-primary={onOpenInstance ? "" : undefined}
                    onClick={() => openSettingsTab(onOpenInstance, instance.id)}
                  >
                    {t("settings:override.open")}
                  </Button>
                }
              />
            ))}
          </ul>
        ) : (
          <div className="vx-settings-overrides-empty">
            <p>{t("settings:noOverrides")}</p>
            <Button variant="secondary" size="sm" onClick={() => onOpenLibrary?.()}>
              {t("settings:manageInLibrary")}
            </Button>
          </div>
        )}
      </section>
    </div>
  );
}
