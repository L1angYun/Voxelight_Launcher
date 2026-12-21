import { useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { ChevronDown, ChevronUp, Download, Layers3, Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import type { CheckedItem } from "./installQueue";
import { Button, IconButton } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { LoadingStatus } from "../../components/ui/LoadingStatus";
import { StatusMark } from "../../components/ui/StatusMark";
import { MOTION, motionDuration } from "../../design/motion";
import { useMotionTier } from "../../design/useMotionTier";
import { errorText } from "../../lib/formatters";
import { GlassSurface } from "../../visual/glass/GlassSystem";
import { ProjectArt } from "./ProjectCard";
import type { InstallQueue } from "./useInstallQueue";
import type { useQueueFlight } from "./useQueueFlight";

function queueIssue({ error, problem, blockedBy }: CheckedItem, t: TFunction) {
  if (error) return errorText(error.code, t, error.params);
  switch (problem) {
    case undefined: return "";
    case "queue.conflict": return t("discover:queue.conflict", { names: blockedBy?.join(", ") });
    case "queue.unverified": return t("discover:queue.unverified");
    case "noCompatibleVersion": return t("discover:noCompatibleVersion");
    case "installTarget.manual.title": return t("discover:installTarget.manual.title");
    default: return t("discover:installTarget.reason." + problem);
  }
}

function QueueReview({ queue }: { queue: InstallQueue }) {
  const { t } = useTranslation();
  const { review, instance } = queue;
  const ready = review?.rows.filter(row => row.pin).length ?? 0;
  const checking = review?.phase === "checking";
  const installing = review?.phase === "installing";
  const finished = review?.phase === "finished";
  const required = new Set(review?.rows.flatMap(row => row.pin
    ? row.required.map(dep => JSON.stringify([row.item.source, dep.projectId, dep.name])) : []));
  return <Dialog open={Boolean(review)} onOpenChange={open => { if (!open) queue.close(); }}
    titleIcon={<Layers3 />} title={t("discover:queue.review")}
    description={instance && t("discover:installTarget.installInto", { name: instance.name }) + "  /  " + instance.versionId}
    className="vx-queue-review"
    footer={installing
      ? <Button loading={queue.stopping} onClick={() => void queue.cancel()}>{t("discover:installTarget.cancel")}</Button>
      : <>
        <Button variant="ghost" onClick={queue.close}>{t(checking ? "common:actions.cancel" : "common:actions.close")}</Button>
        {!checking && (finished || !ready) ? <Button onClick={() => void queue.check()}>{t("common:actions.retry")}</Button> : null}
        {!checking && !finished && ready > 0 ? <Button variant="primary" icon={<Download />} onClick={() => void queue.confirm()}>
          {t("discover:installCount", { count: ready })}
        </Button> : null}
      </>}>
    <LoadingStatus active={checking}>{t("discover:queue.checking")}</LoadingStatus>
    {review && !checking ? <div className="vx-queue-review__body">
      <p role="status">{finished
        ? t(review.cancelled ? "discover:queue.cancelled" : "discover:queue.partial", { done: review.completed, left: review.rows.length })
        : installing ? t("discover:installing") + " " + (review.rows.find(row => row.item.key === queue.installingKey)?.item.project.title ?? "")
          : t("discover:queue.summary", { ready, total: review.rows.length, dependencies: required.size })}</p>
      <div className="vx-queue-review__list">
        {review.rows.map(row => {
          const { item, required, selectedVersionId } = row;
          const issue = queueIssue(row, t);
          const source = item.source === "modrinth" ? "Modrinth" : "CurseForge";
          return <div className="vx-queue-review__row" key={item.key}>
            <ProjectArt className="vx-queue-icon" iconUrl={item.project.icon_url} />
            <div><strong>{item.project.title}</strong>
              <small>{source}{" / "}{t("discover:type." + item.resourceType)}
                {selectedVersionId ? " / " + selectedVersionId : null}
              </small>
              {issue ? <p className="vx-queue-issue">{issue}</p> : required.length
                ? <small>{t("discover:queue.requires", { names: required.map(dep => dep.name || dep.projectId).join(", ") })}</small> : null}
            </div>
            <StatusMark state={issue ? "warning" : queue.installingKey === item.key ? "busy" : finished || installing ? "unknown" : "ok"} />
          </div>;
        })}
      </div>
      {!finished && !installing ? <small>{t("discover:queue.disclosure")}</small> : null}
    </div> : null}
  </Dialog>;
}

export function QueueDock({ queue, flight }: { queue: InstallQueue; flight: ReturnType<typeof useQueueFlight> }) {
  const { t } = useTranslation();
  const { tier } = useMotionTier();
  const [expanded, setExpanded] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const deck = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const full = tier === "full";
  const count = queue.items.length;
  const incoming = flight.landed.length < count;
  useLayoutEffect(() => {
    if (incoming && deck.current) deck.current.scrollLeft = 0;
  }, [incoming, count, flight.landed.length]);
  const shown = [...flight.landed].reverse().slice(0, expanded ? undefined : 4);
  const duration = motionDuration(tier, "slow");
  useLayoutEffect(() => { if (!count) setExpanded(false); }, [count]);
  return <>
    <div className="vx-queue-anchor" ref={root}>
      <AnimatePresence>
        {count ? <motion.div key="queue" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
          transition={{ duration: motionDuration(tier, "enter") }} className="vx-queue-dock" data-expanded={expanded} data-motion={tier}
          onKeyDown={event => { if (event.key === "Escape" && expanded) { setExpanded(false); toggle.current?.focus(); } }}>
          <GlassSurface variant="bar" overlayRim className="vx-queue-surface" role="region" aria-label={t("discover:queue.title")}>
            {/* Measure the next slot with the real deck rules without shifting landed icons. */}
            {incoming ? <div className="vx-queue-deck vx-queue-probe" inert aria-hidden="true">
              <div className="vx-queue-tile"><div ref={flight.target} className="vx-queue-icon" /><span /></div>
              {shown.slice(0, expanded ? undefined : 3).map(item =>
                <div className="vx-queue-tile" key={item.key}><div className="vx-queue-icon" /></div>)}
            </div> : null}
            <motion.div ref={deck} className="vx-queue-deck" key={tier === "fade" && expanded ? "open" : "stack"}
              initial={tier === "fade" ? { opacity: 0 } : false}
              animate={{ opacity: 1 }} transition={{ duration: motionDuration(tier, "content") }}>
              <AnimatePresence initial={false} mode="popLayout">
                {shown.map((item, index) => <motion.button key={item.key} type="button"
                  className="vx-queue-tile" data-tile={item.key} layout={full ? "position" : false}
                  initial={full ? false : { opacity: 0 }} animate={{ opacity: 1, rotate: expanded ? 0 : [4, -5, 4, -7][index] }}
                  exit={{ opacity: 0, scale: full ? .84 : 1 }}
                  transition={{ duration, ease: MOTION.ease, rotate: { duration: full ? duration : 0 } }}
                  tabIndex={expanded ? 0 : -1} disabled={queue.busy}
                  aria-label={expanded ? t("discover:queue.remove", { name: item.project.title }) : t("discover:queue.expand")}
                  title={item.project.title + " / " + (item.source === "modrinth" ? "Modrinth" : "CurseForge")}
                  onClick={() => {
                    if (!expanded) { setExpanded(true); return; }
                    const next = root.current?.querySelectorAll<HTMLButtonElement>("[data-tile]");
                    (next?.[index + 1] ?? next?.[index - 1] ?? toggle.current)?.focus({ preventScroll: true });
                    queue.remove(item.key);
                  }}>
                  <ProjectArt className="vx-queue-icon" iconUrl={item.project.icon_url} />
                  <span>{item.project.title}</span><X aria-hidden="true" />
                </motion.button>)}
              </AnimatePresence>
            </motion.div>
            <motion.button type="button" className="vx-queue-label" layout={full ? "position" : false}
              transition={{ duration, ease: MOTION.ease }} ref={toggle} aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
              <span><strong aria-live="polite">{t("discover:queue.count", { count })}</strong>
                <small>{queue.instance?.name}</small></span>
              {expanded ? <ChevronDown /> : <ChevronUp />}
            </motion.button>
            <IconButton label={t("discover:queue.clear")} icon={<Trash2 />} disabled={queue.busy} onClick={queue.clear} />
            <Button className="vx-queue-check" icon={<Download />} disabled={queue.busy && !queue.minimized} onClick={() => void queue.check()}>
              {queue.minimized ? t("discover:installing") : t("discover:installCount", { count })}
            </Button>
          </GlassSurface>
        </motion.div> : null}
      </AnimatePresence>
    </div>
    <QueueReview queue={queue} />
  </>;
}
