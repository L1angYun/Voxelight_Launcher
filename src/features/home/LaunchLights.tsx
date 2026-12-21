// SPDX-License-Identifier: GPL-3.0-only
import { useId, useLayoutEffect, useRef, useState } from "react";
import { useLauncher } from "../../app/controller/LauncherProvider";
import { deriveConsolePhase } from "./launchConsoleHelpers";
import "./launch-lights.css";

type Moment = "gate" | "handoff" | "cancel" | "return";

// Coordinates are in the character panel's local space. The ground line is
// pinned to the same projected point as the feet, independent of camera size.
const arch = [
  [82, 401], [82, 373], [82, 345], [82, 317], [82, 289], [82, 261],
  [82, 233], [82, 205], [82, 177], [82, 149], [82, 121], [82, 93],
  [110, 93], [110, 65], [138, 65], [166, 65], [194, 65],
];

// Take the origin once, in the island's own coordinates. The path ends at
// the foot of the gate and moves with it as the camera settles. A quick
// handoff can arrive without a visible step strip, so the gate also stands alone.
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
    if (![x, y, bend].every(Number.isFinite) || bend >= 82) return;
    const lift = Math.min(116, (94 - bend) / 3);
    node.setAttribute("d", `M${x} ${y}H${bend}C${bend + lift} ${y} ${94 - lift} ${413 - lift} 94 413`);
  }, []);
  return (
    <g fill="none" stroke="currentColor" strokeLinecap="square">
      <path ref={path} className="vx-gate__flight" pathLength="1" strokeWidth="4" />
    </g>
  );
}

function Gate({ id, opening, lattice }: { id: string; opening: boolean; lattice: boolean }) {
  return (
    <>
      <defs>
        <g id={id + "-block"} data-gate-material={lattice ? "lattice" : "solid"}>
          {lattice ? (
            <path d="M2 2H25 M2 9H25 M2 16H25 M2 23H25" stroke="currentColor"
              strokeWidth="2.5" strokeDasharray="2.5 4.5" fill="none" />
          ) : (
            <>
              <path d="M0 0h24v24H0z" fill="var(--world-ink)" opacity=".56" />
              <path d="M0 0l5 -5h24l-5 5z" fill="var(--gate-core)" opacity=".68" />
              <path d="M24 0l5 -5v24l-5 5z" fill="currentColor" opacity=".56" />
              <path d="M0 0h24v24H0z" fill="var(--accent-soft)" stroke="var(--accent-border)" />
            </>
          )}
        </g>
        <g id={id + "-lamp"}>
          <use href={"#" + id + "-block"} />
          <circle cx="12" cy="12" r="30" fill={"url(#" + id + ")"} />
          <path d="M9 9h6v6H9z" fill="var(--gate-core)" />
        </g>
      </defs>
      <GateFlight />
      <g className="vx-gate__halo" fill={"url(#" + id + ")"}>
        <ellipse cx="108" cy="265" rx="38" ry="185" />
        <ellipse cx="332" cy="265" rx="38" ry="185" />
        <ellipse cx="220" cy="417" rx="172" ry="22" />
        <ellipse cx="220" cy="105" rx="100" ry="50" />
      </g>
      {[false, true].map(right => (
        <g key={String(right)} transform={right ? "translate(440 0) scale(-1 1)" : undefined}>
          {arch.map(([x, y], i) => (
            <g key={i} transform={`translate(${x} ${y})`}>
              <use className="vx-gate__block" href={"#" + id + (i % 5 === 0 ? "-lamp" : "-block")}
                style={{ animationDelay: `calc(var(--gate-lead, 0s) + var(--duration-sweep) * ${i} / ${arch.length})` }} />
            </g>
          ))}
          <path className="vx-gate__rim" d="M116 422V126h28V98h76" fill="none"
            stroke="var(--gate-core)" opacity=".72" strokeWidth={lattice ? 1 : 1.5} pathLength="1" strokeDasharray="1" />
          {opening && [0, 1, 2, 3, 4].map(i => (
            <g key={i} transform={`translate(220 ${175 + 35 * i}) scale(${1 - .08 * i} 1)`}>
              <path className="vx-gate__spark" d="M-3 -3h6v6h-6z"
                style={{ animationDelay: `calc(var(--gate-lead, 0s) + var(--duration-fast) * ${i} / 4)` }} />
            </g>
          ))}
        </g>
      ))}
    </>
  );
}

function Campfire({ id, lattice }: { id: string; lattice: boolean }) {
  return (
    <g transform="translate(346 421)">
      {[0, 1, 2, 3, 4, 5, 6].map(i => (
        <g key={i} transform={`scale(${i % 2 ? -.76 : 1} ${.6 + i * .1})`}>
          <path className="vx-camp__ember" d="M-3 -3h6v6h-6z"
            style={{ animationDelay: `calc(var(--duration-fast) * ${i} / 6)` }} />
        </g>
      ))}
      <g className="vx-camp__fire">
        <ellipse cy="-15" rx="48" ry="42" opacity=".62" fill={"url(#" + id + ")"} />
        <ellipse cy="1" rx="64" ry="10" fill={"url(#" + id + ")"} />
        {[-1, 0, 1].map(column => (
          <g key={column} data-ember="" transform={`translate(${column * 13} ${column === 0 ? -18 : -6})`}>
            <path d="M-5 0h10v10h-10Z" fill="var(--camp-flame)" />
            <path d="M-5 0l3 -3h10L5 0z" fill="var(--camp-core)" />
            <path d="M5 0l3 -3v10L5 10z" fill="var(--optical-warm)" />
            <path d="M-1 -8v-19" fill="none" stroke="var(--camp-core)" strokeWidth={lattice ? 2 : 3}
              strokeDasharray={lattice ? "2 5" : "4 8"} opacity=".8" />
          </g>
        ))}
      </g>
    </g>
  );
}

/** Only the initiating Home sees a launch. Exit events are consumed once,
 * even when Home remounts after a page switch or the window regains focus. */
export function LaunchLights({ instanceId, requested }: { instanceId: string; requested: boolean }) {
  const { config, preparing, preparingInstanceId, progress, lastLaunchedGameId, selectedGamePid,
    running, gamePid, lastCleanExit } = useLauncher();
  const id = useId();
  const [moment, setMoment] = useState<Moment | null>(null);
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

  if (!moment) return null;
  const returning = moment === "return";
  const lattice = config.worldMaterial === "lattice";
  return (
    <svg aria-hidden="true" focusable="false" className="vx-launch-lights" data-moment={moment}
      viewBox="0 0 440 440" preserveAspectRatio="xMidYMax meet"
      onAnimationEnd={event => { if (event.target === event.currentTarget) setMoment(null); }}>
      <defs>
        <radialGradient id={id}>
          <stop stopColor="currentColor" stopOpacity=".82" />
          <stop offset="1" stopColor="currentColor" stopOpacity="0" />
        </radialGradient>
      </defs>
      {returning ? <Campfire id={id} lattice={lattice} /> :
        <Gate id={id} opening={moment === "handoff"} lattice={lattice} />}
    </svg>
  );
}
