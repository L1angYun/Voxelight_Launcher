// SPDX-License-Identifier: GPL-3.0-only

export function noticeVisible(
  code: string,
  params: Record<string, unknown> | undefined,
  page: string,
): boolean {
  if (code === "game.crashed") return true;
  if (code === "game.exited" || code === "game.exitedNamed") {
    const exitCode = params?.code;
    const requestedStop = Boolean(params?.requestedStop);
    const normalExit = requestedStop || exitCode === 0 || exitCode === "—";
    return page !== "home" || !normalExit;
  }
  if (code === "game.launched" || code === "game.launchedNamed" || code === "game.stopped") {
    return page !== "home";
  }
  // The launch console already shows the cancelled preparation in place; a
  // toast at that focal frame only competes with the capsule and the thaw.
  if (code === "preparation.cancelRequested") return page !== "home";
  return true;
}
