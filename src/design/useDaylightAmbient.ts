import { useCallback, useEffect, useState } from "react";
import {
  AMBIENT_DAYLIGHT_EVENT,
  DAYLIGHT_REFRESH_MS,
  readAmbientDaylightEnabled,
  resolveDaylightPhase,
  writeAmbientDaylightEnabled,
  type DaylightPhase,
} from "./daylightAmbient";

export function useDaylightAmbient(ambientEnabled: boolean): {
  enabled: boolean;
  setEnabled: (next: boolean) => void;
  phase: DaylightPhase;
} {
  const [enabled, setEnabledState] = useState<boolean>(readAmbientDaylightEnabled);
  const [phase, setPhase] = useState<DaylightPhase>(() => resolveDaylightPhase());

  const setEnabled = useCallback((next: boolean) => {
    setEnabledState(next);
    writeAmbientDaylightEnabled(next);
    if (next) setPhase(resolveDaylightPhase());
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
    const timer = window.setInterval(() => {
      if (!document.hidden) setPhase(resolveDaylightPhase());
    }, DAYLIGHT_REFRESH_MS);
    const onVisibility = () => {
      if (!document.hidden) setPhase(resolveDaylightPhase());
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [ambientEnabled, enabled]);

  return { enabled, setEnabled, phase };
}
