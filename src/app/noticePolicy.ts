// SPDX-License-Identifier: GPL-3.0-only

/**
 * Where a launcher notice shows: as a toast, in place on the page (which keeps
 * the notice and needs no toast), or nowhere because the page already says it.
 */
export type NoticePlacement = "toast" | "page" | "none";

export interface NoticeView {
  page: string;
  /** The instance in Home's dock, whose crash Home's card reports. */
  homeInstanceId?: string;
}

export function noticePlacement(
  code: string,
  params: Record<string, unknown> | undefined,
  { page, homeInstanceId }: NoticeView,
): NoticePlacement {
  if (code === "game.crashed" || code === "game.patchedLwjgl") {
    // Home's card reports the crash of the instance it shows, with the actions
    // for it; a toast beside it would say the same twice. The card does not name
    // the game, so another instance's crash keeps its named toast. The one-time
    // note that a start used the patched lwjgl.dll goes the same way.
    const instanceId = params?.instanceId;
    const onCard = page === "home" && typeof instanceId === "string" && instanceId === homeInstanceId;
    return onCard ? "page" : "toast";
  }
  if (code === "game.exited" || code === "game.exitedNamed") {
    const exitCode = params?.code;
    const requestedStop = Boolean(params?.requestedStop);
    const normalExit = requestedStop || exitCode === 0 || exitCode === "—";
    return page === "home" && normalExit ? "none" : "toast";
  }
  if (code === "game.launched" || code === "game.launchedNamed" || code === "game.stopped") {
    return page === "home" ? "none" : "toast";
  }
  // The launch console already shows the cancelled preparation in place; a
  // toast at that focal frame only competes with the capsule and the thaw.
  if (code === "preparation.cancelRequested") return page === "home" ? "none" : "toast";
  return "toast";
}
