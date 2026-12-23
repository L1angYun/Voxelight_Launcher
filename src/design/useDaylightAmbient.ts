import { useCallback, useEffect, useState } from "react";
import { useLocalWeather } from "../lib/localWeather";
import {
  AMBIENT_DAYLIGHT_EVENT,
  DAYLIGHT_REFRESH_MS,
  readAmbientDaylightEnabled,
  resolveDaylightPhase,
  solarMinute,
  sunDate,
  writeAmbientDaylightEnabled,
  type DaylightPhase,
} from "./daylightAmbient";

export function useDaylightAmbient(ambientEnabled: boolean): {
  enabled: boolean;
  setEnabled: (next: boolean) => void;
  phase: DaylightPhase;
  /**
   * The moment on the sun curve, refreshed every ten minutes. The ambient
   * field is coloured from it, so it follows the curve instead of stepping at
   * phase boundaries. The local weather brings the real sunrise and sunset.
   */
  at: Date;
} {
  const { weather } = useLocalWeather();
  const sunrise = weather?.sunrise, sunset = weather?.sunset;
  const now = useCallback(() => sunDate(new Date(), sunrise && sunset ? { sunrise, sunset } : null), [sunrise, sunset]);
  const [enabled, setEnabledState] = useState<boolean>(readAmbientDaylightEnabled);
  const [at, setAt] = useState<Date>(now);
  // The same minute keeps its date, so nothing is coloured again for it.
  const follow = useCallback(() => setAt((last) => {
    const next = now();
    return solarMinute(last) === solarMinute(next) ? last : next;
  }), [now]);

  const setEnabled = useCallback((next: boolean) => {
    setEnabledState(next);
    writeAmbientDaylightEnabled(next);
    if (next) follow();
  }, [follow]);

  useEffect(() => {
    const syncPreference = () => {
      setEnabledState(readAmbientDaylightEnabled());
    };
    window.addEventListener(AMBIENT_DAYLIGHT_EVENT, syncPreference);
    window.addEventListener("storage", syncPreference);
    return () => {
      window.removeEventListener(AMBIENT_DAYLIGHT_EVENT, syncPreference);
      window.removeEventListener("storage", syncPreference);
    };
  }, []);

  useEffect(() => {
    if (!enabled || !ambientEnabled) return;
    follow();
    const tick = () => {
      if (!document.hidden) follow();
    };
    const timer = window.setInterval(tick, DAYLIGHT_REFRESH_MS);
    document.addEventListener("visibilitychange", tick);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [ambientEnabled, enabled, follow]);

  return { enabled, setEnabled, phase: resolveDaylightPhase(at), at };
}
