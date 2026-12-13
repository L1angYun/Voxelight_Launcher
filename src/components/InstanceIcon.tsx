// SPDX-License-Identifier: GPL-3.0-only
import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import { command, desktop, type Instance } from "../lib/launcher";
import { loaderFamily, loaderFamilyForVersionDirectory } from "../lib/instanceLoader";
import { InstanceIconTile } from "./InstanceIconTiles";
import "./instance-icon.css";

const IconFailures = createContext<{
  keys: ReadonlySet<string>;
  remember: (key: string) => void;
} | null>(null);

/** Keep known fallbacks when an instance moves between surfaces. */
export function InstanceIconCacheProvider({ children }: { children: ReactNode }) {
  const [keys, setKeys] = useState<ReadonlySet<string>>(() => new Set());
  const remember = useCallback((key: string) => {
    setKeys(previous => previous.has(key) ? previous : new Set([...previous, key]));
  }, []);
  return <IconFailures.Provider value={{ keys, remember }}>{children}</IconFailures.Provider>;
}

export type IconInstance = Pick<Instance, "id" | "iconPath" | "versionId" | "createdAt"> & { loader?: string | null };

export function InstanceIcon({ instance, preview }: { instance: IconInstance; preview?: string }) {
  const { id, iconPath, loader, versionId, createdAt } = instance;
  const failures = useContext(IconFailures);
  const [localFailure, setLocalFailure] = useState<string>();
  const remember = failures?.remember ?? setLocalFailure;
  const [image, setImage] = useState<{ key: string; src: string }>();
  // A new instance record can reuse the ID and path of a deleted pack.
  const key = desktop && iconPath ? JSON.stringify([id, createdAt, iconPath]) : null;
  const requestKey = key && localFailure !== key && !failures?.keys.has(key) ? key : null;

  useEffect(() => {
    if (preview || !requestKey || !iconPath) return;
    let active = true;
    void command<string | null>("read_instance_icon", { instanceId: id, iconPath }).then(src => {
      if (!active) return;
      if (src) setImage({ key: requestKey, src });
      else remember(requestKey);
    }, () => {
      if (active) remember(requestKey);
    });
    return () => { active = false; };
  }, [id, iconPath, preview, requestKey, remember]);

  const declared = loaderFamily(loader);
  const profile = loaderFamilyForVersionDirectory(versionId);
  const family = (declared === "unknown" || declared === "vanilla") && profile !== "vanilla" ? profile : declared;
  const src = preview ?? (image?.key === requestKey ? image.src : undefined);

  return (
    <span className="vx-instance-icon" data-custom={src ? "true" : undefined} aria-hidden="true">
      {src && requestKey ? <img className="vx-instance-icon-image" src={src} alt="" onError={() => remember(requestKey)} />
        : <InstanceIconTile family={family === "unknown" ? "other" : family} />}
    </span>
  );
}
