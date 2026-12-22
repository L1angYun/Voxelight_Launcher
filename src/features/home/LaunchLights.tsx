// SPDX-License-Identifier: GPL-3.0-only
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { setLaunchCue, type LaunchMoment } from "../../components/world/launchStage";
import { MOTION } from "../../design/motion";
import { playSound } from "../../lib/sounds";
import { deriveConsolePhase } from "./launchConsoleHelpers";
import "./launch-lights.css";

/** One gate block as a share of the character panel, whose view box is 440 units. */
const BLOCK = 40;
/** Where the light meets the ground: the foot of the gate's left pillar. */
const FOOT = { x: 58, y: 410 };

// Take the origin once, in the island's own coordinates. The path ends at
// the foot of the gate, which the world renderer raises on the island. A quick
// handoff can arrive without a visible step strip, so the gate also rises alone.
function GateFlight() {
  const path = useRef<SVGPathElement>(null);
  useLayoutEffect(() => {
    const node = path.current;
    const home = node?.closest(".vx-home");
    const step = home?.querySelector('[data-launch-step="starting"] .vx-launch-steps__node');
    const dock = step?.closest("[data-home-dock]");
    const matrix = node?.getScreenCTM();
    if (!node || !step || !dock || !matrix) return;
    const inverse = matrix.inverse();
    const icon = step.getBoundingClientRect();
    const edge = dock.getBoundingClientRect().right;
    const { x, y } = new DOMPoint(icon.left + icon.width / 2, icon.bottom + icon.height * .375).matrixTransform(inverse);
    const bend = new DOMPoint(edge, icon.bottom).matrixTransform(inverse).x;
    // Stay in the gap below the caption until clear of the glass.
    if (![x, y, bend].every(Number.isFinite) || bend >= FOOT.x - 12) return;
    const lift = Math.min(116, (FOOT.x - bend) / 3);
    node.setAttribute("d", `M${x} ${y}H${bend}C${bend + lift} ${y} ${FOOT.x - lift} ${FOOT.y - lift} ${FOOT.x} ${FOOT.y}`);
  }, []);
  return (
    <g fill="none" stroke="currentColor" strokeLinecap="square">
      <path ref={path} className="vx-gate__flight" pathLength="1" strokeWidth="4" />
    </g>
  );
}

/** How long a moment stays set. A gate waits for the game, so it has no end of its own. */
function momentMs(moment: LaunchMoment, delayMs: number): number | null {
  const stage = MOTION.stage;
  if (moment === "handoff") return (delayMs + stage.travelMs + stage.litMs) / stage.hurry + stage.releaseMs;
  if (moment === "return") return stage.fireMs + stage.douseMs;
  return moment === "cancel" ? stage.fallMs : null;
}

/** Decides which launch moment plays on the island; the world renderer draws it.
 * Only the initiating Home sees a launch. Exit events are consumed once,
 * even when Home remounts after a page switch or the window regains focus. */
export function LaunchLights({ instanceId, requested }: { instanceId: string; requested: boolean }) {
  const { preparing, preparingInstanceId, progress, lastLaunchedGameId, selectedGamePid,
    running, gamePid, lastCleanExit } = useLauncher();
  const art = useRef<SVGSVGElement>(null);
  const [moment, setMoment] = useState<LaunchMoment | null>(null);
  const previous = useRef({ requested, lastLaunchedGameId, lastCleanExit });
  const starting = requested && preparingInstanceId === instanceId &&
    deriveConsolePhase({ preparing, running: false, progress }) === "starting";
  const busy = preparing || !!gamePid || running.length > 0;

  useLayoutEffect(() => {
    const before = previous.current;
    previous.current = { requested, lastLaunchedGameId, lastCleanExit };
    if (!document.hasFocus() || document.hidden) {
      setMoment(null);
    } else if (lastCleanExit !== before.lastCleanExit && lastCleanExit?.instanceId === instanceId && !busy) {
      setMoment("return");
      playSound("return");
    } else if (lastLaunchedGameId && lastLaunchedGameId !== before.lastLaunchedGameId && selectedGamePid
      && (requested || before.requested)) {
      setMoment("handoff");
    } else if (starting) {
      setMoment("gate");
    } else {
      setMoment(current => {
        if (current === "gate") return "cancel";
        if ((current === "return" && busy) || (current === "handoff" && !selectedGamePid)) return null;
        return current;
      });
    }
  }, [starting, requested, instanceId, lastLaunchedGameId, selectedGamePid, busy, lastCleanExit]);

  useLayoutEffect(() => {
    if (!moment) return;
    const clear = () => setMoment(null);
    window.addEventListener("blur", clear);
    return () => window.removeEventListener("blur", clear);
  }, [moment]);

  useLayoutEffect(() => {
    const node = art.current;
    if (!moment || !node) { setLaunchCue(null); return; }
    const { width, height } = node.getBoundingClientRect();
    const delayMs = node.querySelector(".vx-gate__flight[d]") ? MOTION.stage.leadMs : 0;
    setLaunchCue({ moment, cell: Math.min(width, height) / 440 * BLOCK, delayMs });
    const ms = momentMs(moment, delayMs);
    // The first block lands with the first note. A gate that is hurried or
    // called off no longer keeps that time, so its sound fades.
    if (ms === null) return playSound("gate-open", { delayMs: delayMs + MOTION.stage.travelMs });
    const timer = setTimeout(() => setMoment(null), ms);
    return () => clearTimeout(timer);
  }, [moment]);
  useEffect(() => () => setLaunchCue(null), []);

  if (!moment) return null;
  return (
    <svg ref={art} aria-hidden="true" focusable="false" className="vx-launch-lights" data-moment={moment}
      viewBox="0 0 440 440" preserveAspectRatio="xMidYMax meet">
      {(moment === "gate" || moment === "handoff") && <GateFlight />}
    </svg>
  );
}
