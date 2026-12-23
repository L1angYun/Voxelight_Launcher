import { LocateFixed, MapPin } from "lucide-react";
import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { Button } from "../../components/ui/Button";
import { Collapse } from "../../components/ui/Collapse";
import { Select } from "../../components/ui/Select";
import { WORLD_WEATHERS, type WorldWeather } from "../../components/world/types";
import { weatherIcon } from "../../components/world/weatherIcons";
import { useWorldAvailability } from "../../components/world/worldAvailability";
import { ICON } from "../../design/icons";
import { formatDate } from "../../i18n/format";
import { temperatureText, useLocalWeather, type LocalWeather } from "../../lib/localWeather";
import { GlassSurface } from "../../visual/glass/GlassSystem";

type Choice = WorldWeather | "local";
const choices: readonly string[] = ["local", ...WORLD_WEATHERS];
const snowy: readonly WorldWeather[] = ["snow", "blizzard"];

function changeKey({ starts, kind }: NonNullable<LocalWeather["change"]>) {
  if (snowy.includes(kind)) return starts ? "home:weather.snowStarts" : "home:weather.snowEnds";
  return starts ? "home:weather.rainStarts" : "home:weather.rainEnds";
}

export function HomeWeather({ onChoosePlace }: { onChoosePlace?: () => void }) {
  const { t, i18n } = useTranslation();
  const { config, saveConfig, run } = useLauncher();
  const availability = useWorldAvailability();
  const readingId = useId();
  const { weather, error } = useLocalWeather();
  const [wanted, setWanted] = useState<Choice | null>(null);
  const next = useRef<Choice | null>(null);
  const current = wanted ?? config.worldWeather ?? "clouds";

  // The choice shows at once. One made during a save waits for it, and only the last counts.
  async function choose(value: string) {
    if (current === value || !choices.includes(value)) return;
    const saving = next.current !== null;
    next.current = value as Choice;
    setWanted(next.current);
    if (saving) return;
    let tried: Choice | null = null;
    while (next.current !== tried) {
      const patch: { worldWeather: Choice } = { worldWeather: next.current };
      tried = patch.worldWeather;
      await run("settings.save", () => saveConfig({ ...config, ...patch }, { appearancePatch: patch }));
    }
    next.current = null;
    setWanted(null);
  }

  // Without the 3D scene there is no weather to see.
  if (availability === "css") return null;

  const local = current === "local" ? weather : null;
  const LocalIcon = local ? weatherIcon(local.kind, !local.day) : LocateFixed;
  const change = local?.change;
  const lost = current === "local" && !local && /^weather\.location/.test(error ?? "");
  const place = current === "local" ? config.weatherPlace?.name : undefined;
  const reading = local ? `${t(`settings:localWeather.kinds.${local.kind}`)} ${temperatureText(local.temperature)}` : undefined;

  return <div className="vx-home-weather" data-no-world-hover>
    <Select material="glass" compact aria-label={t("settings:fields.worldWeather")}
      value={current} onChange={choose} aria-busy={wanted !== null}
      triggerLabel={reading} aria-describedby={reading ? readingId : undefined}
      triggerIcon={local ? <LocalIcon size={ICON.sm} aria-hidden="true" /> : undefined}
      triggerTitle={place}
      showSelectedMetadata={false}
      minimumMenuWidth={320}
      options={[
        { value: "local", label: t("settings:worldWeather.local"), metadata: t("settings:localWeather.choice"),
          icon: <LocalIcon size={ICON.sm} aria-hidden="true" /> },
        ...WORLD_WEATHERS.map((value) => {
          const Icon = weatherIcon(value);
          return { value, label: t(`settings:worldWeather.${value}`), icon: <Icon size={ICON.sm} aria-hidden="true" /> };
        }),
      ]} />
    {reading ? <span id={readingId} className="sr-only">{reading}</span> : null}
    <Collapse open={Boolean(change) || lost}>
      {lost ? (
        <Button variant="secondary" size="sm" icon={<MapPin size={ICON.sm} aria-hidden="true" />} onClick={onChoosePlace}>
          {t("home:weather.choosePlace")}
        </Button>
      ) : change ? (
        <GlassSurface variant="control" className="vx-home-weather__change" role="status">
          {t(changeKey(change), {
            time: formatDate(change.at * 1000, i18n.language, { dateStyle: undefined, timeStyle: "short", timeZone: undefined }),
          })}
        </GlassSurface>
      ) : null}
    </Collapse>
  </div>;
}
