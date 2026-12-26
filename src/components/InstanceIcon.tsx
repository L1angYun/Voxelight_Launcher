// SPDX-License-Identifier: GPL-3.0-only
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { command, desktop, type Instance } from "../lib/launcher";
import { loaderFamily, loaderFamilyForVersionDirectory } from "../lib/instanceLoader";
import { InstanceIconTile } from "./InstanceIconTiles";
import "./instance-icon.css";

/** `null`: there is no picture. `damaged`: the one picture that could not be shown. */
type IconEntry = { src: string | null; damaged?: string; visit?: number; identity: string };
const INACTIVE_ICON_COUNT = 256;
const INACTIVE_ICON_BYTES = 16 * 1024 * 1024;

/** Count two bytes per character, even for engines that store Base64 as ASCII. */
function pruneIcons(entries: ReadonlyMap<string, IconEntry>, mounted: ReadonlyMap<string, number>) {
  let remaining = INACTIVE_ICON_BYTES;
  let count = 0;
  const seen = new Set<string>();
  let trimmed: Map<string, IconEntry> | undefined;
  for (const [key, entry] of [...entries].reverse()) {
    const replaced = seen.has(entry.identity);
    seen.add(entry.identity);
    if (mounted.has(key)) continue;
    const bytes = 2 * ((entry.src?.length ?? 0) + (entry.damaged?.length ?? 0));
    if (replaced || count >= INACTIVE_ICON_COUNT || bytes > remaining) {
      trimmed ??= new Map(entries);
      trimmed.delete(key);
    } else {
      remaining -= bytes;
      count += 1;
    }
  }
  return trimmed ?? entries;
}

function useIconStore(watchFocus: boolean) {
  const [entries, setEntries] = useState<ReadonlyMap<string, IconEntry>>(() => new Map());
  // Counts how often the user came back to this window: another launcher may have changed an icon.
  const [visit, setVisit] = useState(0);
  const mounted = useRef(new Map<string, number>());
  const pruning = useRef(false);
  const retain = useCallback((key: string) => {
    const users = mounted.current;
    users.set(key, (users.get(key) ?? 0) + 1);
    return () => {
      const left = (users.get(key) ?? 1) - 1;
      if (left) users.set(key, left);
      else {
        users.delete(key);
        if (pruning.current) return;
        pruning.current = true;
        // All releases in the same commit share one pass over inactive icons.
        queueMicrotask(() => {
          pruning.current = false;
          setEntries(previous => pruneIcons(previous, users));
        });
      }
    };
  }, []);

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

  const settle = useCallback((key: string, identity: string, src: string | null, at: number) => {
    setEntries(previous => {
      const known = previous.get(key);
      if (known?.src === src && known.visit === at) return previous;
      const next = new Map(previous);
      next.delete(key);
      next.set(key, { identity, src, visit: at, damaged: known?.src === src ? known.damaged : undefined });
      return pruneIcons(next, mounted.current);
    });
  }, []);
  const reject = useCallback((key: string, identity: string, src: string) => {
    setEntries(previous => new Map(previous).set(key, { ...previous.get(key), identity, src, damaged: src }));
  }, []);
  return useMemo(() => ({ entries, visit, retain, settle, reject }), [entries, visit, retain, settle, reject]);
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
  const { entries, visit, retain, settle, reject } = useContext(IconStore) ?? ownStore;
  // A new instance record can reuse the ID and path of a deleted pack.
  const identity = JSON.stringify([id, createdAt]);
  const key = JSON.stringify([id, createdAt, iconPath || null]);
  const readAt = entries.get(key)?.visit;
  useEffect(() => retain(key), [retain, key]);

  useEffect(() => {
    if (!desktop || preview || readAt === visit) return;
    let active = true;
    const answer = (src: string | null) => { if (active) settle(key, identity, src, visit); };
    // Without a path of its own the instance shows the icon its folder holds.
    void command<string | null>("read_instance_icon", { instanceId: id, iconPath: iconPath || null })
      .then(src => answer(src || null), () => answer(null));
    return () => { active = false; };
  }, [id, iconPath, preview, key, identity, visit, readAt, settle]);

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
        onAnimationEnd={() => setTileFor(null)} onError={() => reject(key, identity, src)} /> : null}
    </span>
  );
}
