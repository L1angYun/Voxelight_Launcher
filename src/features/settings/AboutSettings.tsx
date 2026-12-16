import { useTranslation } from "react-i18next";
import { FolderOpen } from "lucide-react";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { Button } from "../../components/ui/Button";
import { command } from "../../lib/launcher";
import packageJson from "../../../package.json";
import type { SettingsSectionProps } from "./types";
import { UpdateSettings } from "./UpdateSettings";
import { PatchedLwjglLearnMore } from "../lwjgl/PatchedLwjgl";
import "../../components/ui/spec-nameplate.css";

export function AboutSettings({ focusUpdates, onFocusHandled, onError, ...props }: Pick<SettingsSectionProps, "config" | "onPersistedPatch" | "onError"> & {
  focusUpdates?: number;
  onFocusHandled?: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="vx-settings-section">
      <header><h2>{t("settings:section.about")}</h2><p>{t("settings:aboutDescription")}</p></header>
      <section className="vx-settings-group vx-settings-about">
        <h3>{packageJson.name === "voxelight-launcher" ? "Voxelight" : packageJson.name}</h3>
        <dl className="vx-spec-plate">
          <dt>{t("settings:about.version")}</dt><dd>{packageJson.version}</dd>
          <dt>{t("settings:about.license")}</dt><dd>{packageJson.license}</dd>
          <dt>{t("settings:about.typeface")}</dt><dd>{t("settings:about.typefaceCredit")}</dd>
          <dt>{t("settings:about.lwjgl")}</dt>
          <dd data-settings-target="about-lwjgl">{t("settings:about.lwjglCredit")} <PatchedLwjglLearnMore /></dd>
          <dt>{t("settings:about.source")}</dt>
          <dd data-settings-target="about-source"><ExternalLink url={packageJson.homepage}>{packageJson.homepage}</ExternalLink></dd>
        </dl>
        <p>{t("settings:about.dataNotice")}</p>
        <p>{t("settings:about.secretNotice")}</p>
      </section>
      <UpdateSettings {...props} onError={onError} focusRequest={focusUpdates} onFocusHandled={onFocusHandled} />
      <section className="vx-settings-group" data-settings-target="about-diagnostics">
        <h3>{t("settings:about.diagnostics")}</h3>
        <p>{t("settings:about.diagnosticsDescription")}</p>
        <div className="vx-action-row">
          <Button
            variant="secondary"
            icon={<FolderOpen size={15} />}
            onClick={() => void command("open_folder", { kind: "logs" }).catch(onError)}
          >
            {t("settings:about.openLogs")}
          </Button>
        </div>
      </section>
    </div>
  );
}
