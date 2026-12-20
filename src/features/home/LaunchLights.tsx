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

function Gate({ id, opening, lattice }: { id: string; opening: boolean; lattice: boolean }) {
  return (
    <>
      <defs>
        <g id={id + "-block"}>
          <path d="M0 0h24v24H0z" fill="var(--world-ink)" />
          <path d="M0 0h24v24H0z" fill="var(--accent-ink)" opacity=".38" />
          <path d="M0 0l5 -5h24l-5 5z" fill="var(--accent-ink)" />
          <path d="M24 0l5 -5v24l-5 5z" fill="var(--gate-core)" opacity=".8" />
          {lattice && <path d="M10 10h4v4h-4z" />}
        </g>
        <g id={id + "-lamp"}>
          <use href={"#" + id + "-block"} />
          <path d="M0 0h24v24H0z" fill="var(--accent-ink)" />
          <path d="M0 0h24v3H0zM9 9h6v6H9z" />
          <circle cx="12" cy="12" r="34" fill={"url(#" + id + ")"} opacity=".6" />
        </g>
      </defs>
      <g className="vx-gate__halo" fill={"url(#" + id + ")"}>
        <ellipse cx="220" cy="245" rx="202" ry="235" />
        <ellipse cx="220" cy="417" rx="172" ry="22" />
        <ellipse cx="220" cy="105" rx="100" ry="50" />
      </g>
      {[false, true].map(right => (
        <g key={String(right)} transform={right ? "translate(440 0) scale(-1 1)" : undefined}>
          {arch.map(([x, y], i) => (
            <g key={i} transform={`translate(${x} ${y})`}>
              <use className="vx-gate__block" href={"#" + id + (i % 5 === 0 ? "-lamp" : "-block")}
                style={{ animationDelay: `calc(var(--duration-slow) * ${i} / ${arch.length})` }} />
            </g>
          ))}
          <path className="vx-gate__rim" d="M116 422V126h28V98h76" fill="none"
            stroke="var(--gate-core)" strokeWidth="2" pathLength="1" strokeDasharray="1" />
          {opening && [0, 1, 2, 3, 4].map(i => (
            <g key={i} transform={`translate(220 ${175 + 35 * i}) scale(${1 - .08 * i} 1)`}>
              <path className="vx-gate__spark" d="M-3 -3h6v6h-6z"
                style={{ animationDelay: `calc(var(--duration-fast) * ${i} / 4)` }} />
            </g>
          ))}
        </g>
      ))}
    </>
  );
}

function Campfire({ id }: { id: string }) {
  return (
    <g transform="translate(346 421)">
      {[0, 1, 2, 3, 4, 5, 6].map(i => (
        <g key={i} transform={`scale(${i % 2 ? -.76 : 1} ${.6 + i * .1})`}>
          <path className="vx-camp__ember" d="M-3 -3h6v6h-6z"
            style={{ animationDelay: `calc(var(--duration-fast) * ${i} / 6)` }} />
        </g>
      ))}
      <g className="vx-camp__fire">
        <ellipse cy="-23" rx="75" ry="80" opacity=".65" fill={"url(#" + id + ")"} />
        <ellipse cy="3" rx="76" ry="16" fill={"url(#" + id + ")"} />
        <path fill="var(--optical-warm)" d="M-29 -5l34 -5 23 6 -34 6zM-25 0l19 6 31 -5v6l-31 5 -19 -6z" />
        <path fill="var(--camp-flame)" d="M-19 -4v-19h7v-18h6v9h6v-26h6v14h6v17h6v23z" />
        <path fill="var(--camp-core)" d="M-9 -3v-16h6v-12h6v10h6v18z" />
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
      {returning ? <Campfire id={id} /> :
        <Gate id={id} opening={moment === "handoff"} lattice={config.worldMaterial === "lattice"} />}
    </svg>
  );
}
