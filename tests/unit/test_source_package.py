# SPDX-License-Identifier: GPL-3.0-only
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[2]
NATIVE_INPUTS = {
    "src-tauri/app.manifest",
    "src-tauri/tests/build_config.rs",
}
# Voxelight Setup is the published installer, so its source ships too.
SETUP_INPUTS = {
    "setup/index.html",
    "setup/vitest.config.ts",
    "setup/src/main.tsx",
    "setup/src/App.tsx",
    "setup/src-tauri/Cargo.toml",
    "setup/src-tauri/Cargo.lock",
    "setup/src-tauri/build.rs",
    "setup/src-tauri/tauri.conf.json",
    "setup/src-tauri/app.manifest",
    "setup/src-tauri/capabilities/default.json",
    "setup/src-tauri/permissions/setup.toml",
    "setup/src-tauri/src/main.rs",
    "setup/src-tauri/src/lib.rs",
}
# The patched LWJGL libraries the Rust build embeds, with their licence texts and
# pinned hashes, and the sources and scripts they are rebuilt from.
LWJGL_INPUTS = {
    *(f"third-party/lwjgl/windows-x64/{version}/lwjgl.dll" for version in ("3.2.1", "3.2.2", "3.3.1", "3.3.2", "3.3.3")),
    "third-party/lwjgl/hashes.json",
    "third-party/lwjgl/licenses/LICENSE.md",
    "third-party/lwjgl/licenses/libffi_license.txt",
    "third-party/lwjgl/licenses/dyncall_license.txt",
}
LWJGL_SOURCES = {
    "third-party/lwjgl/README.md",
    "third-party/lwjgl/SHA256SUMS",
    "third-party/lwjgl/patches/lwjgl-3.3.1-dllmain-thread-detach.patch",
    "third-party/lwjgl/scripts/build.mjs",
    "third-party/lwjgl/scripts/inputs.json",
    "third-party/lwjgl/scripts/harness.mjs",
    "third-party/lwjgl/harness/lwjgl_detach_race.c",
    "licenses/lwjgl/LICENSE.md",
}
# Build outputs and dependencies that can sit inside the Setup tree.
SETUP_OUTPUTS = (
    "setup/src-tauri/gen/schemas/desktop-schema.json",
    "setup/src-tauri/target/release/voxelight-setup.exe",
    "setup/node_modules/fixture-package/index.js",
    "dist/setup/index.html",
)


class SourcePackageTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        directory = tempfile.TemporaryDirectory(prefix="voxelight-source-package-")
        cls.addClassCleanup(directory.cleanup)
        root = Path(directory.name)
        archive_path = root / "source.zip"
        subprocess.run(
            [sys.executable, "-B", ROOT / "scripts/package-source.py", "--output", archive_path],
            cwd=ROOT,
            check=True,
            capture_output=True,
        )
        with zipfile.ZipFile(archive_path) as archive:
            prefix = archive.namelist()[0].split("/", 1)[0]
            cls.members = {name.removeprefix(f"{prefix}/") for name in archive.namelist()}
            with archive.open(f"{prefix}/SOURCE_MANIFEST.json") as manifest:
                cls.manifest = json.load(manifest)
                cls.manifest_paths = {entry["path"] for entry in cls.manifest["files"]}
            archive.extractall(root)
        cls.extracted = root / prefix
        spec = importlib.util.spec_from_file_location(
            "source_package_test_subject", cls.extracted / "scripts/package-source.py"
        )
        cls.package = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.package)

    def test_manifest_names_the_commit_and_whether_the_checkout_was_clean(self):
        git = lambda *args: subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout
        self.assertEqual(self.manifest["commit"], git("rev-parse", "HEAD").strip())
        self.assertEqual(self.manifest["tree"], git("rev-parse", "HEAD^{tree}").strip())
        self.assertEqual(self.manifest["dirty"], bool(git("status", "--porcelain").strip()))

    def test_source_zip_contains_windows_manifest_and_build_config_test(self):
        self.assertEqual(NATIVE_INPUTS - self.members, set())
        self.assertEqual(NATIVE_INPUTS - self.manifest_paths, set())

    def test_source_zip_contains_every_image_the_readmes_show(self):
        shown = set()
        for readme in ("README.md", "README.zh-CN.md"):
            text = (ROOT / readme).read_text(encoding="utf-8")
            shown.update(re.findall(r"docs/images/[\w./-]+", text))
        self.assertTrue(shown)
        self.assertEqual(shown - self.members, set())

    def test_source_zip_contains_the_root_documents_the_readmes_link(self):
        documents = {
            "CONTRIBUTING.md",
            "CONTRIBUTING.zh-CN.md",
            "SECURITY.md",
            "SECURITY.zh-CN.md",
        }
        self.assertEqual(documents - self.members, set())
        self.assertEqual(documents - self.manifest_paths, set())

    def test_source_zip_contains_the_patched_lwjgl_builds_and_their_sources(self):
        self.assertEqual((LWJGL_INPUTS | LWJGL_SOURCES) - self.members, set())
        self.assertEqual((LWJGL_INPUTS | LWJGL_SOURCES) - self.manifest_paths, set())
        patch = (self.extracted / "third-party/lwjgl/patches/lwjgl-3.3.1-dllmain-thread-detach.patch").read_bytes()
        self.assertNotIn(b"\r\n", patch, "git apply needs the patch with LF line endings")

    def test_source_zip_contains_voxelight_setup_sources(self):
        self.assertEqual(SETUP_INPUTS - self.members, set())
        self.assertEqual(SETUP_INPUTS - self.manifest_paths, set())
        tracked = subprocess.run(
            ["git", "ls-files", "-z", "--", "setup"], cwd=ROOT, capture_output=True
        )
        if tracked.returncode != 0:
            self.skipTest("not a git checkout")
        setup_files = {name for name in tracked.stdout.decode("utf-8").split("\0") if name}
        self.assertTrue(setup_files)
        self.assertEqual(setup_files - self.members, set())
        self.assertEqual(setup_files - self.manifest_paths, set())

    def test_packager_leaves_setup_build_outputs_out(self):
        created = []
        try:
            for relative in SETUP_OUTPUTS:
                path = self.extracted / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"synthetic build output")
                created.append(path)
            selected = {path.as_posix() for path in self.package.source_files()}
            for relative in SETUP_OUTPUTS:
                with self.subTest(path=relative):
                    self.assertNotIn(relative, selected)
            self.assertIn("setup/src-tauri/src/lib.rs", selected)
        finally:
            for path in created:
                path.unlink(missing_ok=True)

    def test_packager_rejects_extracted_tree_missing_a_build_input(self):
        inputs = NATIVE_INPUTS | {"src-tauri/build.rs", "src-tauri/tauri.conf.json"} | SETUP_INPUTS | LWJGL_INPUTS
        for relative in sorted(inputs):
            with self.subTest(path=relative):
                path = self.extracted / relative
                original = path.read_bytes() if path.is_file() else None
                path.unlink(missing_ok=True)
                try:
                    with self.assertRaises(RuntimeError) as error:
                        self.package.source_files()
                    self.assertIn(relative, str(error.exception))
                finally:
                    if original is not None:
                        path.write_bytes(original)

    def test_packager_leaves_local_configuration_and_account_data_out(self):
        private = (
            "setup/src-tauri/.cargo/config.toml",
            "tests/profile/state.json",
            "tests/profile/secrets/account.bin",
            "tests/profile/refresh-token.dpapi",
            "src/.mcp.json",
            "src/.claude/settings.local.json",
            "src/AGENTS.md",
            "scripts/.env.local",
        )
        # Git ignores this one, so only the list of known files keeps it out.
        ignored = "tests/ignored-profile/notes.txt"
        created = []

        def git(*arguments):
            subprocess.run(["git", *arguments], cwd=self.extracted, check=True, capture_output=True)

        try:
            for relative in (*private, ignored):
                path = self.extracted / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"synthetic local data")
                created.append(path)
            selected = {path.as_posix() for path in self.package.source_files()}
            self.assertIn(ignored, selected, "an extracted archive has no Git to ask")
            for relative in private:
                with self.subTest(path=relative):
                    self.assertNotIn(relative, selected)

            git("init", "--quiet")
            (self.extracted / ".git/info").mkdir(exist_ok=True)
            (self.extracted / ".git/info/exclude").write_text("tests/ignored-profile/\n", encoding="utf-8")
            selected = {path.as_posix() for path in self.package.source_files()}
            self.assertNotIn(ignored, selected)
            self.assertIn("setup/src-tauri/src/lib.rs", selected)
        finally:
            for path in created:
                path.unlink(missing_ok=True)

            def writable(function, path, _error):
                Path(path).chmod(0o700)
                function(path)

            if (self.extracted / ".git").exists():
                shutil.rmtree(self.extracted / ".git", onerror=writable)

    def test_packager_keeps_proprietary_skin_asset_exclusion(self):
        relative = Path("public/assets/skins/source-package-test-fixture.png")
        path = self.extracted / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"synthetic asset, not a game texture")
        try:
            self.assertFalse(relative in self.package.source_files(), relative.as_posix())
        finally:
            path.unlink()


if __name__ == "__main__":
    unittest.main()
