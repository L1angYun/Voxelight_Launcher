import type { LatencyBand } from "../../features/multiplayer/latency";
import { cn } from "../../lib/utils";
import { StatusWeave, type StatusWeaveKind } from "./StatusWeave";
import "./status-mark.css";

export type StatusMarkState =
  | "ok"
  | "running"
  | "online"
  | "good"
  | "slow"
  | "warn"
  | "warning"
  | "offline"
  | "stopped"
  | "error"
  | "unknown"
  | "busy"
  | "starting";

export type StatusMarkShape = "square" | "hollow" | "diamond" | "diamond-compact";
export type StatusMarkTone = "success" | "warning" | "danger" | "info" | "muted";

export interface StatusMarkDescriptor {
  shape: StatusMarkShape;
  tone: StatusMarkTone;
  weaveStatus: StatusWeaveKind;
}

export const STATUS_MARK_MAP: Record<StatusMarkState, StatusMarkDescriptor> = {
  ok: { shape: "square", tone: "success", weaveStatus: "ready" },
  running: { shape: "square", tone: "success", weaveStatus: "running" },
  online: { shape: "square", tone: "success", weaveStatus: "ready" },
  good: { shape: "square", tone: "success", weaveStatus: "ready" },
  slow: { shape: "square", tone: "warning", weaveStatus: "paused" },
  warn: { shape: "square", tone: "warning", weaveStatus: "paused" },
  warning: { shape: "square", tone: "warning", weaveStatus: "paused" },
  offline: { shape: "hollow", tone: "warning", weaveStatus: "paused" },
  stopped: { shape: "hollow", tone: "muted", weaveStatus: "paused" },
  error: { shape: "diamond", tone: "danger", weaveStatus: "error" },
  unknown: { shape: "diamond-compact", tone: "muted", weaveStatus: "paused" },
  busy: { shape: "square", tone: "info", weaveStatus: "downloading" },
  starting: { shape: "square", tone: "info", weaveStatus: "downloading" },
};

/** Resolves shape, semantic tone, and StatusWeave kind for a StatusMark state. */
export function resolveStatusMark(state: StatusMarkState): StatusMarkDescriptor & { state: StatusMarkState } {
  return { state, ...STATUS_MARK_MAP[state] };
}

/** Maps a multiplayer latency band onto a StatusMarkState. */
export function latencyBandToStatus(band: LatencyBand): StatusMarkState {
  switch (band) {
    case "good":
      return "good";
    case "slow":
      return "slow";
    case "offline":
      return "offline";
    case "unknown":
      return "unknown";
  }
}

/** Maps a StatusWeave kind onto a StatusMarkState. */
export function weaveKindToStatus(kind: StatusWeaveKind): StatusMarkState {
  switch (kind) {
    case "ready":
      return "ok";
    case "running":
      return "running";
    case "downloading":
      return "busy";
    case "paused":
      return "stopped";
    case "error":
      return "error";
  }
}

export interface StatusMarkProps {
  state: StatusMarkState;
  size?: "sm" | "md";
  variant?: "mark" | "weave";
  label?: string;
  hideLabel?: boolean;
  className?: string;
}

/** Shared non-colour-only status indicator using crisp voxel squares, hollow frames, and diamonds. */
export function StatusMark({
  state,
  size = "md",
  variant = "mark",
  label,
  hideLabel = true,
  className,
}: StatusMarkProps) {
  const descriptor = resolveStatusMark(state);
  const hasLabel = label !== undefined && label.length > 0;

  return (
    <span
      className={cn("vx-status-mark", `vx-status-mark--${size}`, className)}
      data-state={state}
      data-shape={descriptor.shape}
      data-tone={descriptor.tone}
      data-size={size}
      data-variant={variant}
      aria-hidden={!hasLabel || undefined}
    >
      {variant === "weave" ? (
        <StatusWeave status={descriptor.weaveStatus} className="vx-status-mark__weave" />
      ) : (
        <span className="vx-status-mark__glyph" aria-hidden="true" />
      )}
      {hasLabel ? (
        <span className={hideLabel ? "sr-only" : "vx-status-mark__label"}>{label}</span>
      ) : null}
    </span>
  );
}
