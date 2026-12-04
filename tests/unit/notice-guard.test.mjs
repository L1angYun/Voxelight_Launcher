import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { readdirSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const root = fileURLToPath(new URL("../..", import.meta.url));
const SOURCE = /\.(?:[cm]?[jt]sx?)$/;
const TEST_FILE = /\.(?:test|spec)\.(?:[cm]?[jt]sx?)$/;

export const ALLOWED_ALERT_OWNERS = new Set([
  "src/components/ui/Notice.tsx",
  "src/components/ui/Field.tsx",
  "src/components/ui/Feedback.tsx",
  "src/components/ui/ToastProvider.tsx",
  "src/components/ui/ErrorSurface.tsx",
]);

/**
 * Report-mode baseline of legacy `role="alert"` usages outside the shared
 * notification primitives. DL-08 migrates these callers to `<Notice>` and
 * zeroes this map; any new file or increase fails immediately.
 */
export const LEGACY_ALERT_ROLE_BASELINE = {
  "src/app/FirstRunTour.tsx": 1,
  "src/app/leaveGuard.tsx": 1,
  "src/app/StorageRecoveryNotice.tsx": 1,
  "src/components/ui/ExternalLink.tsx": 1,
  "src/features/accounts/AccountList.tsx": 1,
  "src/features/accounts/AppearancePanel.tsx": 1,
  "src/features/accounts/LoginDialog.tsx": 1,
  "src/features/assistant/AssistantDialog.tsx": 1,
  "src/features/discover/InstallTargetDialog.tsx": 2,
  "src/features/discover/ProjectDetailsDrawer.tsx": 2,
  "src/features/downloads/DownloadsPage.tsx": 1,
  "src/features/library/CreateInstanceDialog.tsx": 4,
  "src/features/library/InstanceContent.tsx": 1,
  "src/features/library/InstanceDetailPage.tsx": 3,
  "src/features/library/InstanceLogs.tsx": 2,
  "src/features/library/InstanceOverview.tsx": 3,
  "src/features/library/InstanceWorlds.tsx": 2,
  "src/features/library/LauncherSources.tsx": 3,
  "src/features/library/LibraryPage.tsx": 1,
  "src/features/library/ModpackUpdate.tsx": 1,
  "src/features/multiplayer/ImportServerDialog.tsx": 2,
  "src/features/multiplayer/ManagedServerPanel.tsx": 2,
  "src/features/multiplayer/MultiplayerPage.tsx": 1,
  "src/features/settings/GameSettings.tsx": 1,
  "src/features/settings/SettingsPage.tsx": 2,
  "src/features/settings/UpdateSettings.tsx": 2,
  "src/features/updates/UpdateDialog.tsx": 1,
  "src/visual/character/CharacterCanvas.tsx": 1,
};

function scriptKind(fileName) {
  if (/\.tsx$/.test(fileName)) return ts.ScriptKind.TSX;
  if (/\.[cm]?ts$/.test(fileName)) return ts.ScriptKind.TS;
  if (/\.jsx$/.test(fileName)) return ts.ScriptKind.JSX;
  return ts.ScriptKind.JS;
}

function expressionContainsAlert(node) {
  let found = false;
  const visit = (child) => {
    if (found) return;
    if (ts.isStringLiteralLike(child) && child.text === "alert") {
      found = true;
      return;
    }
    ts.forEachChild(child, visit);
  };
  visit(node);
  return found;
}

export function findAlertRoleUsages(text, fileName = "sample.tsx") {
  const source = ts.createSourceFile(fileName, text, ts.ScriptTarget.Latest, true, scriptKind(fileName));
  const usages = [];
  const visit = (node) => {
    if (ts.isJsxAttribute(node) && node.name.getText(source) === "role" && node.initializer) {
      const init = node.initializer;
      const isAlert = (ts.isStringLiteralLike(init) && init.text === "alert")
        || (ts.isJsxExpression(init) && init.expression && expressionContainsAlert(init.expression));
      if (isAlert) {
        const line = source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1;
        usages.push({ line, text: node.getText(source) });
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return usages.sort((a, b) => a.line - b.line);
}

function collectSourceFiles(directory, rootDir) {
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const full = join(directory, entry.name);
    const rel = relative(rootDir, full).replaceAll("\\", "/");
    if (entry.isDirectory()) {
      if (rel === "src/test" || rel.startsWith("src/test/")) continue;
      files.push(...collectSourceFiles(full, rootDir));
    } else if (SOURCE.test(entry.name) && !TEST_FILE.test(entry.name)) {
      files.push({ full, rel });
    }
  }
  return files;
}

export function scanNoticeGuard(rootDir = root, baseline = LEGACY_ALERT_ROLE_BASELINE) {
  const files = collectSourceFiles(join(rootDir, "src"), rootDir);
  const errors = [];
  const legacy = {};
  for (const { full, rel } of files.sort((a, b) => a.rel.localeCompare(b.rel))) {
    if (ALLOWED_ALERT_OWNERS.has(rel)) continue;
    const usages = findAlertRoleUsages(readFileSync(full, "utf8"), full);
    if (!usages.length) continue;
    legacy[rel] = usages.length;
    const allowed = baseline[rel] ?? 0;
    if (usages.length > allowed) {
      const lines = usages.map((hit) => `${rel}:${hit.line} ${hit.text}`).join("\n  ");
      errors.push(`${rel}: ${usages.length} role="alert" usages exceed baseline ${allowed}; use <Notice> instead:\n  ${lines}`);
    }
  }
  return {
    scannedFiles: files.length,
    errors,
    legacy,
    legacyTotal: Object.values(legacy).reduce((sum, count) => sum + count, 0),
  };
}

test("findAlertRoleUsages catches literal and conditional role='alert' and ignores safe constructs", () => {
  assert.deepEqual(
    findAlertRoleUsages('export const A = () => <p role="alert">Boom</p>;').map((u) => u.line),
    [1],
  );
  assert.deepEqual(
    findAlertRoleUsages('export const B = () => <div role={"alert"} />;').map((u) => u.line),
    [1],
  );
  assert.deepEqual(
    findAlertRoleUsages('export const C = ({ err }: { err: boolean }) => <p role={err ? "alert" : "status"} />;').map((u) => u.line),
    [1],
  );
  for (const safe of [
    '<div role="status">Saved</div>',
    '<p role="note">Hint</p>',
    'const x = "role=\\"alert\\"";',
    '// <p role="alert">comment</p>',
    'container.querySelector(\'[role="alert"]\');',
  ]) {
    assert.deepEqual(findAlertRoleUsages(safe), [], safe);
  }
});

test("scanNoticeGuard allows shared owners, excludes tests, and blocks new or increased alert usages", () => {
  const sandbox = mkdtempSync(join(tmpdir(), "vx-notice-guard-"));
  try {
    mkdirSync(join(sandbox, "src/components/ui"), { recursive: true });
    mkdirSync(join(sandbox, "src/features/demo"), { recursive: true });
    mkdirSync(join(sandbox, "src/test"), { recursive: true });

    writeFileSync(join(sandbox, "src/components/ui/Notice.tsx"), 'export const Notice = () => <div role="alert" />;');
    writeFileSync(join(sandbox, "src/test/helper.tsx"), 'export const Helper = () => <div role="alert" />;');
    writeFileSync(join(sandbox, "src/features/demo/Demo.test.tsx"), 'export const T = () => <div role="alert" />;');
    writeFileSync(join(sandbox, "src/features/demo/Legacy.tsx"), 'export const Legacy = () => <p role="alert">Err</p>;');

    const ok = scanNoticeGuard(sandbox, { "src/features/demo/Legacy.tsx": 1 });
    assert.deepEqual(ok.errors, []);
    assert.deepEqual(ok.legacy, { "src/features/demo/Legacy.tsx": 1 });

    writeFileSync(join(sandbox, "src/features/demo/NewBad.tsx"), 'export const NewBad = () => <p role="alert">New</p>;');
    const bad = scanNoticeGuard(sandbox, { "src/features/demo/Legacy.tsx": 1 });
    assert.equal(bad.errors.length, 1);
    assert.match(bad.errors[0], /NewBad\.tsx/);

    writeFileSync(
      join(sandbox, "src/features/demo/Legacy.tsx"),
      'export const Legacy = () => <><p role="alert">1</p><p role="alert">2</p></>;',
    );
    const regressed = scanNoticeGuard(sandbox, { "src/features/demo/Legacy.tsx": 1 });
    assert.equal(regressed.errors.length, 2);
  } finally {
    rmSync(sandbox, { recursive: true, force: true });
  }
});

test("src/ adds no new role='alert' usages outside Notice and legacy baseline", () => {
  const result = scanNoticeGuard(root);
  assert.ok(result.scannedFiles > 200, `expected the whole src/ tree, found ${result.scannedFiles} files`);
  assert.deepEqual(result.errors, [], result.errors.join("\n"));
});
