// SPDX-License-Identifier: GPL-3.0-only
import { Check, ChevronDown, LocateFixed, MapPin } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { AnchoredPopup, useAnchoredPopup } from "../../components/ui/AnchoredListbox";
import { Button } from "../../components/ui/Button";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { ICON } from "../../design/icons";
import { formatDate } from "../../i18n/format";
import { command, desktop } from "../../lib/launcher";
import { temperatureText, useLocalWeather, type FoundPlace, type WeatherPlace } from "../../lib/localWeather";
import { GlassSurface } from "../../visual/glass/GlassSystem";

const SEARCH_DELAY_MS = 350;

/**
 * Where the local weather is taken from: a town typed and picked from the list
 * of real ones, or Windows' own location while the field is empty.
 */
export function WeatherPlaceField({ place, onChange }: { place: WeatherPlace | null; onChange: (place: WeatherPlace | null) => void }) {
  const { t, i18n } = useTranslation();
  const local = useLocalWeather();
  const id = useId();
  const listId = `${id}-places`, hintId = `${id}-hint`, nowId = `${id}-now`;
  const anchorRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  // Null shows the chosen place; typed text looks for another one.
  const [text, setText] = useState<string | null>(null);
  const [found, setFound] = useState<FoundPlace[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const query = text?.trim() ?? "";
  const [search, setSearch] = useState("");
  // Without a search, the list offers the way back to Windows' location.
  const options: (FoundPlace | null)[] = query ? found ?? [] : [null];
  const popup = useAnchoredPopup({
    triggerRef: anchorRef as unknown as RefObject<HTMLButtonElement | null>,
    count: Math.max(1, options.length), row: "lg", minimumWidth: 280,
  });
  const { open, openRef, show, close, popupRef, scrollRef } = popup;

  useEffect(() => {
    setFound(null);
    setFailed(false);
    if (!search) return;
    let current = true;
    const timer = window.setTimeout(() => {
      command<FoundPlace[]>("find_weather_places", { name: search, language: i18n.language }).then(
        places => { if (current) { setFound(places); setActiveIndex(places.length ? 0 : -1); } },
        () => { if (current) { setFound([]); setFailed(true); } },
      );
    }, SEARCH_DELAY_MS);
    return () => { current = false; window.clearTimeout(timer); };
  }, [i18n.language, search]);

  function leave() {
    setText(null);
    setSearch("");
    if (openRef.current) close();
  }
  function choose(index: number) {
    const picked = options[index];
    if (picked === undefined) return;
    if (picked) onChange({ name: picked.name, latitude: picked.latitude, longitude: picked.longitude });
    else if (place) onChange(null);
    leave();
    inputRef.current?.focus({ preventScroll: true });
  }
  function type(value: string, composing: boolean) {
    setText(value);
    if (composing) return;
    setSearch(value.trim());
    setActiveIndex(value.trim() ? -1 : 0);
    if (!openRef.current) show();
  }
  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!openRef.current) { setActiveIndex(options.length ? 0 : -1); show(); return; }
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActiveIndex(index => Math.max(0, Math.min(options.length - 1, index + step)));
    } else if (event.key === "Enter" && openRef.current && activeIndex >= 0) {
      event.preventDefault();
      choose(activeIndex);
    } else if (event.key === "Escape" && openRef.current) {
      event.preventDefault();
      event.stopPropagation();
      leave();
    }
  }

  const active = open && activeIndex >= 0 && activeIndex < options.length ? activeIndex : -1;
  useLayoutEffect(() => {
    if (active >= 0) scrollRef.current?.querySelector('[data-active="true"]')?.scrollIntoView?.({ block: "nearest" });
  }, [active, scrollRef]);
  const empty = failed ? t("shell:errors.weather.unavailable") : found ? t("settings:localWeather.noMatch") : t("settings:localWeather.searching");
  const time = (at: number, timeZone?: string | null) =>
    formatDate(at, i18n.language, { dateStyle: undefined, timeStyle: "short", timeZone: timeZone ?? undefined });
  const { weather, error } = local;
  const reading = weather && {
    weather: t(`settings:localWeather.kinds.${weather.kind}`), temperature: temperatureText(weather.temperature),
  };
  return (
    <div className="vx-settings-labelled" data-settings-target="appearance-weather-place">
      <span id={id}>{t("settings:localWeather.place")}</span>
      <div className="vx-model-picker" ref={anchorRef} data-open={open || undefined}>
        <input
          ref={inputRef}
          type="text"
          role="combobox"
          data-settings-primary=""
          aria-labelledby={id}
          aria-autocomplete="list"
          aria-expanded={open}
          aria-controls={open ? listId : undefined}
          aria-activedescendant={active >= 0 ? `${listId}-${active}` : undefined}
          aria-describedby={`${nowId} ${hintId}`}
          autoComplete="off"
          spellCheck={false}
          maxLength={80}
          value={text ?? place?.name ?? ""}
          placeholder={open ? t("settings:localWeather.search") : t("settings:localWeather.windows")}
          onChange={(event) => type(event.target.value, (event.nativeEvent as InputEvent).isComposing)}
          // What was typed before is no longer what is meant.
          onCompositionStart={() => setSearch("")}
          onCompositionEnd={(event) => type(event.currentTarget.value, false)}
          onKeyDown={onKeyDown}
          onBlur={(event) => {
            const next = event.relatedTarget as Node | null;
            if (anchorRef.current?.contains(next) || popupRef.current?.contains(next)) return;
            // An emptied field means what its placeholder says.
            if (text === "" && place) onChange(null);
            leave();
          }}
        />
        <button
          type="button"
          className="vx-model-picker__toggle"
          tabIndex={-1}
          aria-label={t("settings:localWeather.place")}
          aria-expanded={open}
          onPointerDown={(event) => event.preventDefault()}
          onClick={() => {
            if (openRef.current) { leave(); return; }
            inputRef.current?.focus({ preventScroll: true });
            setActiveIndex(0);
            show();
          }}
        >
          <ChevronDown className="vx-disclosure-chevron" size={16} aria-hidden="true" />
        </button>
        <AnchoredPopup popup={popup} className="vx-listbox-popover">
          <GlassSurface variant="menu" className="vx-listbox-surface vx-overlay-motion">
            <ul ref={(element) => { scrollRef.current = element; }} id={listId} role="listbox" aria-labelledby={id}
              className="vx-select__listbox vx-anchored-popup__scroll">
              {options.map((option, index) => {
                const selected = option
                  ? option.name === place?.name && option.latitude === place.latitude && option.longitude === place.longitude : !place;
                const Icon = option ? MapPin : LocateFixed;
                return (
                  <li key={option ? `${option.name},${option.region}` : "windows"} id={`${listId}-${index}`} role="option"
                    aria-selected={selected} data-active={index === active} data-has-icon="true" className="vx-select__option"
                    onPointerDown={(event) => event.preventDefault()}
                    onPointerMove={(event) => { if (event.pointerType === "mouse" || event.pointerType === "pen") setActiveIndex(index); }}
                    onClick={() => choose(index)}>
                    <Icon size={ICON.sm} aria-hidden="true" />
                    <span className="vx-select__text">
                      <span className="vx-select__value">{option ? option.name : t("settings:localWeather.windows")}</span>
                      {option?.region ? <span className="vx-select__metadata" title={option.region}>{option.region}</span> : null}
                    </span>
                    {selected ? <Check size={16} data-selected-mark aria-hidden="true" /> : null}
                  </li>
                );
              })}
              {options.length ? null : <li role="presentation" className="vx-weather-place__status">{empty}</li>}
            </ul>
          </GlassSurface>
        </AnchoredPopup>
        <span className="sr-only" aria-live="polite">{open && !options.length ? empty : null}</span>
      </div>
      <small id={nowId} className="vx-weather-place__now" role="status">
        {weather && reading ? <>
          <span>{error ? t("settings:localWeather.last", { ...reading, time: time(local.at) }) : t("settings:localWeather.now", reading)}</span>
          {weather.sunrise && weather.sunset && weather.sunset > weather.sunrise ? (
            <span>{t("settings:localWeather.sun", {
              sunrise: time(weather.sunrise * 1000, weather.zone), sunset: time(weather.sunset * 1000, weather.zone),
            })}</span>
          ) : null}
        </> : error ? t(`shell:errors.${error}`, { defaultValue: t("shell:errors.weather.unavailable") })
          : t("settings:localWeather.loading")}
      </small>
      {error === "weather.locationDenied" ? (
        <div className="vx-action-row">
          <Button variant="ghost" size="sm" onClick={() => void command("open_location_settings").catch(() => {})}>
            {t("settings:localWeather.open")}
          </Button>
        </div>
      ) : null}
      <small id={hintId}>{t("settings:localWeather.hint")}</small>
      <small><ExternalLink url="https://open-meteo.com/" desktop={desktop}>{t("settings:localWeather.source")}</ExternalLink></small>
    </div>
  );
}
