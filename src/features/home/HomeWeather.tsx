import { Cloud, CloudRain, CloudSnow, Sun } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { Select } from "../../components/ui/Select";
import type { WorldWeather } from "../../components/world/types";
import { useWorldAvailability } from "../../components/world/worldAvailability";
import { ICON } from "../../design/icons";

const modes = { clear: Sun, clouds: Cloud, rain: CloudRain, snow: CloudSnow } satisfies Record<WorldWeather, typeof Sun>;

export function HomeWeather() {
  const { t } = useTranslation();
  const { config, saveConfig, run } = useLauncher();
  const availability = useWorldAvailability();
  const [wanted, setWanted] = useState<WorldWeather | null>(null);
  const next = useRef<WorldWeather | null>(null);
  const current = wanted ?? config.worldWeather ?? "clouds";

  // The choice shows at once. One made during a save waits for it, and only the last counts.
  async function choose(value: string) {
    if (current === value || !Object.hasOwn(modes, value)) return;
    const saving = next.current !== null;
    next.current = value as WorldWeather;
    setWanted(next.current);
    if (saving) return;
    let tried: WorldWeather | null = null;
    while (next.current !== tried) {
      const patch: { worldWeather: WorldWeather } = { worldWeather: next.current };
      tried = patch.worldWeather;
      await run("settings.save", () => saveConfig({ ...config, ...patch }, { appearancePatch: patch }));
    }
    next.current = null;
    setWanted(null);
  }

  // Without the 3D scene there is no weather to see.
  if (availability === "css") return null;

  return <div className="vx-home-weather" data-no-world-hover>
    <Select material="glass" compact aria-label={t("settings:fields.worldWeather")}
      value={current} onChange={choose} aria-busy={wanted !== null}
      options={Object.entries(modes).map(([value, Icon]) => ({
        value, label: t(`settings:worldWeather.${value}`), icon: <Icon size={ICON.sm} aria-hidden="true" />,
      }))} />
  </div>;
}
