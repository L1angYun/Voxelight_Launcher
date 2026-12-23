// SPDX-License-Identifier: GPL-3.0-only
import { useEffect } from "react";
import { History, ListChecks } from "lucide-react";
import { useTranslation } from "react-i18next";
import packageJson from "../../package.json";
import { LumenMark, LumenStar } from "../components/ui/LumenStar";
import { LaunchSteps } from "../features/home/LaunchSteps";
import { useLauncherUpdates, type UpdateState } from "../features/updates/LauncherUpdates";
import { command, desktop, type Config } from "../lib/launcher";
import { assistantShortcut } from "./useShortcuts";

export const updateSteps = (["highlights", "start"] as const).map((id) => ({
  id,
  titleKey: `shell:tour.update.${id}.title`,
  bodyKey: `shell:tour.update.${id}.body`,
  shortKey: `shell:tour.update.${id}.short`,
}));

function tourRelease(version: string) {
  const [major, minor] = version.split(/[.+-]/, 2);
  return major === "0" ? `0.${minor}` : major;
}

/** Offer only releases with authored highlights. Older boolean-only profiles finished 0.7. */
export function updateTourDue(config: Pick<Config, "tourCompleted" | "tourVersion">, version = packageJson.version) {
  return config.tourCompleted === true && tourRelease(config.tourVersion ?? "0.7") === "0.7"
    && tourRelease(version) === "0.8";
}

/** Mounted only while an upgrade is pending and the shell is free. */
export function UpdateTourGate({ onReady }: { onReady: () => void }) {
  const { checking, installing, notice } = useLauncherUpdates();
  useEffect(() => {
    if (checking || installing || notice?.installerSize) return;
    if (!desktop) {
      onReady();
      return;
    }
    let active = true;
    let retry: ReturnType<typeof setTimeout> | undefined;
    async function checkIdle() {
      // The update provider may still be restoring a download after a window reload.
      // This local snapshot also covers servers and jobs without a visible task row.
      const state = await command<UpdateState>("get_launcher_update_state").catch(() => null);
      if (!active || !state) return;
      if (state.busy || state.download !== "idle") {
        retry = setTimeout(checkIdle, 1500);
        return;
      }
      onReady();
    }
    void checkIdle();
    return () => {
      active = false;
      clearTimeout(retry);
    };
  }, [checking, installing, notice, onReady]);
  return null;
}

const highlights = [
  { title: "home:quickPlay.title", body: "quickPlay", icon: History },
  { title: "shell:tour.update.streaming", body: "lumen", icon: LumenMark },
  { title: "shell:tour.update.progress", body: "launch", icon: ListChecks },
] as const;

export function UpdateHighlights() {
  const { t } = useTranslation();
  return (
    <ul className="vx-oobe__panel vx-oobe__checks vx-arrive">
      {highlights.map(({ title, body, icon: Icon }) => (
        <li className="vx-oobe__check" key={body}>
          <span className="vx-oobe__map-icon" aria-hidden="true"><Icon width={16} height={16} /></span>
          <span className="vx-oobe__map-text">
            <span className="vx-oobe__map-title">{t(title)}</span>
            <span className="vx-oobe__map-body">{t(`shell:tour.update.highlights.${body}`)}</span>
          </span>
        </li>
      ))}
    </ul>
  );
}

export function UpdateStart() {
  const { t } = useTranslation();
  return (
    <div className="vx-oobe__stack vx-arrive">
      <div className="vx-oobe__panel">
        <span className="vx-oobe__label">{t("shell:tour.update.start.example")}</span>
        <LaunchSteps current="files" failed={false} checkAccount={false} fraction={.4} />
      </div>
      <div className="vx-oobe__panel vx-oobe__lumen">
        <LumenStar />
        <div className="vx-oobe__lumen-text">
          <p className="vx-oobe__lumen-services">{t("shell:tour.update.start.prompt")}</p>
          <p className="vx-oobe__keys">
            <span>{t("shell:tour.update.start.shortcut")}</span>
            <span className="vx-oobe__combo">
              {assistantShortcut(t).map((key) => <kbd key={key}>{key}</kbd>)}
            </span>
          </p>
        </div>
      </div>
    </div>
  );
}
