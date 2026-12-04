import { useCallback, useEffect, useState } from "react";
import {
  AMBIENT_DAYLIGHT_EVENT,
  DAYLIGHT_REFRESH_MS,
  readAmbientDaylightEnabled,
  resolveDaylightPhase,
  solarMinute,
  writeAmbientDaylightEnabled,
  type DaylightPhase,
} from "./daylightAmbient";

export function useDaylightAmbient(ambientEnabled: boolean): {
  enabled: boolean;
  setEnabled: (next: boolean) => void;
  phase: DaylightPhase;
  /**
   * Minutes since midnight, refreshed with the phase every ten minutes. The
   * AppearanceProvider keys its recolour on this value, so the ambient field
   * follows the continuous sun curve instead of stepping at phase boundaries.
   */
  solarMinute: number;
} {
  const [enabled, setEnabledState] = useState<boolean>(readAmbientDaylightEnabled);
  const [phase, setPhase] = useState<DaylightPhase>(() => resolveDaylightPhase());
  const [minute, setMinute] = useState<number>(() => solarMinute());

  const setEnabled = useCallback((next: boolean) => {
    setEnabledState(next);
    writeAmbientDaylightEnabled(next);
    if (next) {
      setPhase(resolveDaylightPhase());
      setMinute(solarMinute());
    }
  }, []);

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
    setPhase(resolveDaylightPhase());
    setMinute(solarMinute());
    const tick = () => {
      if (document.hidden) return;
      setPhase(resolveDaylightPhase());
      setMinute(solarMinute());
    };
    const timer = window.setInterval(tick, DAYLIGHT_REFRESH_MS);
    document.addEventListener("visibilitychange", tick);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [ambientEnabled, enabled]);

  return { enabled, setEnabled, phase, solarMinute: minute };
}
