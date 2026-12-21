// SPDX-License-Identifier: GPL-3.0-only
import { ChevronUp, Globe2, History, Play, Server } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { LauncherPopover, useLauncherPopover } from "../../components/InstanceSwitcher";
import { Button } from "../../components/ui/Button";
import { ListRow } from "../../components/ui/ListRow";
import { SizeGlide } from "../../components/ui/SizeGlide";
import { ICON } from "../../design/icons";
import { MOTION } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { formatDate } from "../../i18n/format";
import { command, type Instance } from "../../lib/launcher";
import { recentServers } from "../../lib/quickPlay";
import type { World } from "../library/types";
import type { ServerEntry } from "../multiplayer/useMultiplayer";
import "./quick-play.css";

export type QuickPlayTarget =
  | { kind: "world"; instanceId: string; folderName: string; snapshot: string }
  | { kind: "server"; instanceId: string; address: string };

interface Place {
  target: QuickPlayTarget;
  name: string;
  detail?: string;
  time: number;
  icon?: string | null;
}

async function placesFor(instanceId: string, versionId: string) {
  const target = { instanceId, versionId };
  const [worlds, servers] = await Promise.allSettled([
    command<Array<World & { snapshot: string }>>("list_quick_play_worlds", target),
    recentServers(instanceId, () => command<ServerEntry[]>("list_servers", target)),
  ]);
  const places: Place[] = [];
  if (worlds.status === "fulfilled") {
    for (const world of worlds.value) {
      if (!world.lastPlayed || !world.snapshot || world.error) continue;
      const duplicate = worlds.value.some(other => other !== world && other.name === world.name);
      places.push({
        target: { kind: "world", instanceId, folderName: world.folderName, snapshot: world.snapshot },
        name: world.name || world.folderName, time: world.lastPlayed,
        detail: duplicate ? world.folderName : world.versionName ?? undefined, icon: world.iconDataUrl,
      });
    }
  }
  if (servers.status === "fulfilled") {
    for (const { server, time } of servers.value) {
      const hidden = server.hideAddress;
      places.push({
        target: { kind: "server", instanceId, address: server.address },
        name: hidden && server.name.trim().toLowerCase() === server.address.trim().toLowerCase() ? "" : server.name, time,
        detail: hidden ? undefined : server.address, icon: server.icon,
      });
    }
  }
  places.sort((a, b) => b.time - a.time);
  return { places, failed: worlds.status === "rejected" || servers.status === "rejected" };
}

function Thumbnail({ place, large }: { place: Place; large?: boolean }) {
  const Glyph = place.target.kind === "world" ? Globe2 : Server;
  return place.icon?.startsWith("data:image/png;base64,") && place.icon.length < 256 * 1024
    ? <img alt="" draggable={false} src={place.icon} />
    : <Glyph size={large ? ICON.xl : ICON.md} />;
}

function Destinations({ places, play }: { places: Place[]; play: (target: QuickPlayTarget) => void }) {
  const { t, i18n } = useTranslation();
  const { tier } = useMotionTier();
  const [active, setActive] = useState(0);
  const frame = useRef<HTMLDivElement>(null);
  const rows = useRef<HTMLDivElement>(null);
  const selected = places[active];
  const kind = (place: Place) => place.target.kind === "world" ? t("home:quickPlay.world") : t("home:quickPlay.server");
  const date = (place: Place) => formatDate(place.time, i18n.language, { timeStyle: "short", timeZone: undefined });
  const title = (place: Place) => place.name || place.detail || kind(place);

  // The incoming picture travels up the thumbnail column. Keep the outgoing
  // picture in its frame while it fades, even when the pointer crosses rows fast.
  useLayoutEffect(() => {
    if (tier !== "full") return;
    const origin = rows.current?.children[active]?.querySelector(".vx-quick-play__thumb");
    const windowFrame = frame.current;
    const picture = windowFrame?.children[active];
    if (!origin || !windowFrame || !picture?.animate) return;
    const a = origin.getBoundingClientRect();
    const b = windowFrame.getBoundingClientRect();
    if (!a.width || !b.width) return;
    const x = a.left - b.left + (a.width - b.width) / 2;
    const y = a.top - b.top + (a.height - b.height) / 2;
    const flight = picture.animate([
      { transform: `translate(${x}px, ${y}px) scale(${a.width / b.width})`, opacity: 0 },
      { transform: "none", opacity: 1 },
    ], { duration: MOTION.duration.slow * 1000, easing: `cubic-bezier(${MOTION.ease})` });
    return () => flight.cancel();
  }, [active, tier]);

  return <>
    <div className="vx-quick-play__preview" aria-hidden="true">
      <div className="vx-quick-play__frame" ref={frame}>
        {places.map((place, index) => <span key={index} data-current={index === active}>
          <Thumbnail place={place} large />
        </span>)}
      </div>
      <SizeGlide swapKey={active} contentClassName="vx-quick-play__caption">
        <strong title={title(selected)}>{title(selected)}</strong>
        <span>{date(selected)}</span>
      </SizeGlide>
    </div>
    <div className="vx-launcher-popover__body" ref={rows}>
      {places.map((place, index) => <div key={index}
        onPointerEnter={event => {
          // Once a row has keyboard focus, keep Enter and Space on the preview.
          // Hovering an unopened list must not steal focus from the trigger.
          if (rows.current?.contains(document.activeElement)) {
            event.currentTarget.querySelector("button")?.focus({ preventScroll: true });
          }
          setActive(index);
        }} onFocus={() => setActive(index)}>
        <ListRow leading={<span aria-hidden="true" className="vx-quick-play__thumb"><Thumbnail place={place} /></span>}
          title={<span title={title(place)}>{title(place)}</span>} selected={index === active} divider={false}
          description={<>
            {kind(place)}
            {place.detail && <span className="vx-quick-play__detail">{place.detail}</span>}
            <span className="sr-only">{date(place)}</span>
          </>}
          meta={<Play size={ICON.sm} aria-hidden="true" />}
          onClick={() => play(place.target)} />
      </div>)}
    </div>
  </>;
}

export function QuickPlay({ instance, onPlay }: {
  instance: Instance;
  onPlay: (target: QuickPlayTarget) => Promise<void>;
}) {
  const { t } = useTranslation();
  const anchorRef = useRef<HTMLButtonElement>(null);
  const layer = useLauncherPopover({ anchorRef, placement: "above", size: [360, 480], compactSize: [320, 460] });
  const [result, setResult] = useState<Awaited<ReturnType<typeof placesFor>>>();
  const [reload, setReload] = useState(0);
  const label = t("home:quickPlay.title");

  useEffect(() => {
    if (!layer.open) return;
    let current = true;
    void placesFor(instance.id, instance.versionId).then(value => {
      if (current) setResult(value);
    });
    return () => { current = false; };
  }, [instance.id, instance.versionId, layer.open, reload]);

  function play(target: QuickPlayTarget) {
    if (!layer.popup.openRef.current) return;
    layer.dismiss();
    // Pass focus to the existing launch/cancel/stop control before the menu leaves.
    anchorRef.current?.closest(".vx-launch-console")?.querySelector<HTMLButtonElement>("[data-launch-primary]")?.focus({ preventScroll: true });
    void onPlay(target);
  }

  return <>
    <button ref={anchorRef} className="vx-quick-play__trigger" type="button" aria-haspopup="dialog"
      aria-expanded={layer.open} aria-controls={layer.open ? layer.id : undefined}
      onClick={() => { if (!layer.open) setResult(undefined); layer.toggle(); }}>
      <History aria-hidden="true" size={ICON.sm} />{label}<ChevronUp size={ICON.xs} aria-hidden="true" />
    </button>
    <LauncherPopover layer={layer} className="vx-quick-play" label={label}>
      <header><strong>{label}</strong><span title={instance.name}>{instance.name}</span></header>
      <SizeGlide contentClassName="vx-quick-play__contents">
        {!result ? <p role="status">{t("common:status.loading")}</p> : <>
          {result.places.length > 0 ? <Destinations places={result.places} play={play} /> : null}
          {result.failed ? <div className="vx-launcher-popover__footer">
            <p role="status">{t("home:quickPlay.failed")}</p>
            <Button size="sm" variant="ghost" onClick={() => {
              layer.contentRef.current?.focus({ preventScroll: true });
              setResult(undefined);
              setReload(value => value + 1);
            }}>{t("common:actions.retry")}</Button>
          </div> : !result.places.length ? <p role="status">{t("home:quickPlay.empty")}</p> : null}
        </>}
      </SizeGlide>
    </LauncherPopover>
  </>;
}
