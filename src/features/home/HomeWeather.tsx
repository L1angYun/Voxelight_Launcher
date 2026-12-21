import { Cloud, CloudRain, CloudSnow, Sun } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { Select } from "../../components/ui/Select";
import type { WorldWeather } from "../../components/world/types";
import { ICON } from "../../design/icons";

const modes = { clear: Sun, clouds: Cloud, rain: CloudRain, snow: CloudSnow } satisfies Record<WorldWeather, typeof Sun>;

export function HomeWeather() {
  const { t } = useTranslation();
  const { config, saveConfig, run } = useLauncher();
  const [saving, setSaving] = useState(false);
  const current = config.worldWeather ?? "clouds";

  async function choose(value: string) {
    if (saving || current === value || !Object.hasOwn(modes, value)) return;
    const patch = { worldWeather: value as WorldWeather };
    setSaving(true);
    try {
      await run("settings.save", () => saveConfig({ ...config, ...patch }, { appearancePatch: patch }));
    } finally {
      setSaving(false);
    }
  }

  return <div className="vx-home-weather" data-no-world-hover>
    <Select material="glass" compact aria-label={t("settings:fields.worldWeather")}
      value={current} onChange={choose} aria-busy={saving}
      options={Object.entries(modes).map(([value, Icon]) => ({
        value, label: t(`settings:worldWeather.${value}`), icon: <Icon size={ICON.sm} aria-hidden="true" />,
      }))} />
  </div>;
}
