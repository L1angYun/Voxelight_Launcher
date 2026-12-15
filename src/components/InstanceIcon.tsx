// SPDX-License-Identifier: GPL-3.0-only
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { command, desktop, type Instance } from "../lib/launcher";
import { loaderFamily, loaderFamilyForVersionDirectory } from "../lib/instanceLoader";
import { InstanceIconTile } from "./InstanceIconTiles";
import "./instance-icon.css";

/** `null`: there is no picture. `damaged`: the one picture that could not be shown. */
type IconEntry = { src: string | null; damaged?: string };

function useIconStore(watchFocus: boolean) {
  const [entries, setEntries] = useState<ReadonlyMap<string, IconEntry>>(() => new Map());
  // Counts how often the user came back to this window: another launcher may have changed an icon.
  const [visit, setVisit] = useState(0);
  const readAt = useRef(new Map<string, number>());

  useEffect(() => {
    if (!watchFocus) return;
    let left = false;
    const leave = () => { left = true; };
    const back = () => {
      if (left) setVisit(value => value + 1);
      left = false;
    };
    window.addEventListener("blur", leave);
    window.addEventListener("focus", back);
    return () => {
      window.removeEventListener("blur", leave);
      window.removeEventListener("focus", back);
    };
  }, [watchFocus]);

  const isCurrent = useCallback((key: string, at: number) => readAt.current.get(key) === at, []);
  const settle = useCallback((key: string, src: string | null, at: number) => {
    readAt.current.set(key, at);
    setEntries(previous => {
      const known = previous.get(key);
      return known && known.src === src ? previous : new Map(previous).set(key, { ...known, src });
    });
  }, []);
  const reject = useCallback((key: string, src: string) => {
    setEntries(previous => new Map(previous).set(key, { src, damaged: src }));
  }, []);
  return useMemo(() => ({ entries, visit, isCurrent, settle, reject }), [entries, visit, isCurrent, settle, reject]);
}

const IconStore = createContext<ReturnType<typeof useIconStore> | null>(null);

/** Keep the icons already read when an instance moves between surfaces. */
export function InstanceIconCacheProvider({ children }: { children: ReactNode }) {
  return <IconStore.Provider value={useIconStore(true)}>{children}</IconStore.Provider>;
}

/** Small pixel art stays sharp; a shape cut out of its square gets no square outline. */
function pictureLook(image: HTMLImageElement): string {
  const look = image.naturalWidth <= 32 ? ["pixels"] : [];
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 8;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (context) {
    context.drawImage(image, 0, 0, 8, 8);
    const alpha = context.getImageData(0, 0, 8, 8).data;
    if ([0, 7, 56, 63].some(corner => alpha[corner * 4 + 3] < 128)) look.push("cutout");
  }
  return look.join(" ");
}

export type IconInstance = Pick<Instance, "id" | "iconPath" | "versionId" | "createdAt"> & { loader?: string | null };

export function InstanceIcon({ instance, preview }: { instance: IconInstance; preview?: string }) {
  const { id, iconPath, loader, versionId, createdAt } = instance;
  const ownStore = useIconStore(false);
  const { entries, visit, isCurrent, settle, reject } = useContext(IconStore) ?? ownStore;
  // A new instance record can reuse the ID and path of a deleted pack.
  const key = JSON.stringify([id, createdAt, iconPath || null]);

  useEffect(() => {
    if (!desktop || preview || isCurrent(key, visit)) return;
    let active = true;
    const answer = (src: string | null) => { if (active) settle(key, src, visit); };
    // Without a path of its own the instance shows the icon its folder holds.
    void command<string | null>("read_instance_icon", { instanceId: id, iconPath: iconPath || null })
      .then(src => answer(src || null), () => answer(null));
    return () => { active = false; };
  }, [id, iconPath, preview, key, visit, isCurrent, settle]);

  const declared = loaderFamily(loader);
  const profile = loaderFamilyForVersionDirectory(versionId);
  const family = (declared === "unknown" || declared === "vanilla") && profile !== "vanilla" ? profile : declared;
  const entry = entries.get(key);
  const src = preview ?? (entry?.src && entry.src !== entry.damaged ? entry.src : undefined);
  const [look, setLook] = useState("");
  // The tile was on screen before the picture: let one fade into the other.
  const [tileFor, setTileFor] = useState<string | null>(null);
  if (!src && tileFor !== key) setTileFor(key);
  const arriving = Boolean(src) && tileFor === key;

  return (
    <span className="vx-instance-icon" data-custom={src ? "true" : undefined} data-look={src && look ? look : undefined}
      data-arriving={arriving ? "true" : undefined} aria-hidden="true">
      {!src || arriving ? <InstanceIconTile family={family === "unknown" ? "other" : family} /> : null}
      {src ? <img className="vx-instance-icon-image" src={src} alt="" onLoad={event => setLook(pictureLook(event.currentTarget))}
        onAnimationEnd={() => setTileFor(null)} onError={() => reject(key, src)} /> : null}
    </span>
  );
}
