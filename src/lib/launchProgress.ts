// SPDX-License-Identifier: GPL-3.0-only
import type { Progress } from "./launcher";

const route = ["metadata", "files", "java", "environment", "account", "starting"] as const;
type Step = typeof route[number];
const offline = route.filter(step => step !== "account");

export function launchRoute(checkAccount: boolean): readonly Step[] {
  return checkAccount ? route : offline;
}

// Follow the launch task, never the percentage of an individual file.
export function launchStep(stage?: string): Step | undefined {
  switch (stage) {
    case "metadata": return "metadata";
    case "assets":
    case "libraries":
    case "verify":
    case "install":
    case "download": return "files";
    case "java-check":
    case "java-runtime":
    case "java": return "java";
    case "natives": return "environment";
    case "account-check": return "account";
    case "complete":
    case "starting": return "starting";
    default: return undefined;
  }
}

type Reading = { step: Step; checkAccount: boolean; fraction: number | null };
export type LaunchProgress = Progress & { launch?: Reading };

function ratio(done: number, total: number) {
  return Number.isFinite(done) && Number.isFinite(total) && total > 0
    ? Math.max(0, Math.min(1, done / total)) : null;
}

// Only the launch owns this reading. The counters on the event still describe
// the current file or batch, which may restart, change size or have no total.
export function measureLaunch(event: Progress, checkAccount: boolean, previous?: Reading): Reading {
  const current = launchStep(event.stage);
  const step = previous && (!current || route.indexOf(previous.step) > route.indexOf(current))
    ? previous.step : current ?? "metadata";
  const account = checkAccount || step === "account";
  const steps = launchRoute(account);
  const local = ratio(event.bytesCompleted, event.bytesTotal) ?? ratio(event.completed, event.total);
  const measured = current === "starting" ? 1 : !current || (current === "metadata" && local === null)
    ? null : Math.min(.99, (steps.indexOf(current) + (local ?? 0)) / (steps.length - 1));
  const fraction = previous?.fraction == null ? measured : Math.max(previous.fraction, measured ?? 0);
  return { step, checkAccount: account, fraction };
}
