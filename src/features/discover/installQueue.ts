import { command, type ResourceProject } from "../../lib/launcher";
import { normalizeError, type LauncherError } from "../../lib/errors";
import type { DiscoverType, ResourceDependency, ResourceProjectDetails, ResourceSource, ResourceTargetPlan, ResourceVersionPage, TargetRow } from "./types";

export interface QueueItem {
  key: string;
  project: ResourceProject;
  source: ResourceSource;
  resourceType: Exclude<DiscoverType, "modpack">;
}

export interface QueueTarget { instanceId: string; versionId: string }
export type FilePin = { resourceVersionId: string } | { fileId: number };
export interface CheckedItem {
  item: QueueItem;
  required: ResourceDependency[];
  conflicts?: ResourceDependency[];
  blockedBy?: string[];
  selectedVersionId?: string;
  pin?: FilePin;
  problem?: "queue.unverified" | "queue.conflict" | "noCompatibleVersion" | "installTarget.manual.title"
    | NonNullable<TargetRow["reason"]>;
  error?: LauncherError;
}

export function queueItem(project: ResourceProject, source: ResourceSource, resourceType: DiscoverType): QueueItem | undefined {
  if (resourceType === "modpack" || project.project_type !== resourceType || !project.project_id) return;
  return { key: source + ":" + project.project_id, project, source, resourceType };
}

export function toggleItem(list: QueueItem[], item: QueueItem) {
  return list.some(row => row.key === item.key) ? list.filter(row => row.key !== item.key) : [...list, item];
}

// CurseForge's planner requires a concrete file. Only use a version the
// native details API marked compatible with the requested instance.
async function curseFile(details: ResourceProjectDetails, args: QueueTarget & { projectId: string; resourceType: string }, current: () => boolean) {
  let match = details.versions.find(version => version.compatible);
  let offset = details.versions.length;
  let more = details.hasMoreVersions;
  while (!match && more && offset <= 300 && current()) {
    const page = await command<ResourceVersionPage>("get_curseforge_project_versions", { ...args, offset });
    match = page.versions.find(version => version.compatible);
    const next = page.nextOffset ?? offset + page.versions.length;
    if (next <= offset) break;
    offset = next;
    more = page.hasMore;
  }
  if (match && /^[1-9]\d*$/.test(match.id) && Number(match.id) <= 0xffff_ffff) return Number(match.id);
}

async function inspect(item: QueueItem, target: QueueTarget, current: () => boolean): Promise<CheckedItem> {
  const { source, resourceType, project } = item;
  const projectId = project.project_id;
  const args = { projectId, resourceType, ...target };
  const row: CheckedItem = { item, required: [] };
  try {
    let fileId: number | undefined;
    if (source === "curseforge") {
      const details = await command<ResourceProjectDetails>("get_curseforge_project_details", args);
      if (details.project.project_id !== projectId || details.project.project_type !== resourceType || !current()) {
        return { ...row, problem: "queue.unverified" };
      }
      fileId = await curseFile(details, args, current);
      if (!fileId) return { ...row, problem: "noCompatibleVersion" };
    }
    if (!current()) return row;
    const plan = await command<ResourceTargetPlan>("resolve_resource_targets", {
      source, projectId, resourceType, ...(fileId ? { fileId } : {}),
    });
    const dest = plan.targets.find(candidate => candidate.kind === "instance"
      && candidate.instanceId === target.instanceId && candidate.versionId === target.versionId);
    if (plan.projectId !== projectId || plan.projectType !== resourceType || !dest) {
      return { ...row, problem: "queue.unverified" };
    }
    if (plan.manualOnly || plan.manualDownload) return { ...row, problem: "installTarget.manual.title" };
    if (!dest.compatible) return { ...row, problem: dest.reason ?? "noCompatibleVersion" };
    if (!dest.resourceVersionId?.trim() || (fileId && dest.resourceVersionId !== String(fileId))) {
      return { ...row, problem: "queue.unverified" };
    }
    // Only this row describes the pinned file. Details combine several releases.
    const dependencies = dest.dependencies ?? [];
    row.required = dependencies.filter(dep => dep.kind === "required");
    row.conflicts = dependencies.filter(dep => dep.kind === "incompatible");
    row.selectedVersionId = dest.resourceVersionId;
    row.pin = fileId ? { fileId } : { resourceVersionId: dest.resourceVersionId };
    return row;
  } catch (error) {
    return { ...row, error: normalizeError(error) };
  }
}

export async function checkQueue(items: QueueItem[], target: QueueTarget, current: () => boolean) {
  const rows: CheckedItem[] = [];
  for (const item of items) {
    if (!current()) break;
    rows.push(await inspect(item, target, current));
  }
  // Project identifiers belong to their source, including in dependency edges.
  const byKey = new Map(rows.filter(row => row.pin).map(row => [row.item.key, row]));
  function block(row: CheckedItem, name: string) {
    row.pin = undefined;
    row.problem = "queue.conflict";
    row.blockedBy ??= [];
    if (!row.blockedBy.includes(name)) row.blockedBy.push(name);
  }
  for (const row of byKey.values()) {
    for (const conflict of row.conflicts ?? []) {
      const other = byKey.get(row.item.source + ":" + conflict.projectId);
      if (!other || other === row) continue;
      block(row, conflict.name || other.item.project.title);
      block(other, row.item.project.title);
    }
  }
  return rows;
}

export async function runBatch(
  rows: CheckedItem[], current: () => boolean,
  install: (item: QueueItem, pin: FilePin) => Promise<void>,
  complete: (item: QueueItem) => void,
) {
  const failures = new Map<string, LauncherError>();
  let cancelled = false;
  for (const { item, pin } of rows) {
    if (!pin) continue;
    if (!current()) { cancelled = true; break; }
    try {
      await install(item, pin);
      complete(item);
    } catch (cause) {
      const error = normalizeError(cause);
      if (error.code === "download.cancelled") { cancelled = true; break; }
      failures.set(item.key, error);
    }
  }
  return { failures, cancelled };
}
