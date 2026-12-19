# SPDX-License-Identifier: GPL-3.0-only
import argparse
import hashlib
import json
import re
from pathlib import Path, PurePosixPath
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parents[1]
ROOT_FILES = {
    ".gitignore",
    "CHANGELOG.md",
    "CONTRIBUTING.md",
    "CONTRIBUTING.zh-CN.md",
    "index.html",
    "LICENSE",
    "NOTICE",
    "README.md",
    "README.zh-CN.md",
    "SECURITY.md",
    "SECURITY.zh-CN.md",
    "THIRD_PARTY_NOTICES.md",
    "package.json",
    "package-lock.json",
    "playwright.config.ts",
    "tsconfig.json",
    "vite.config.ts",
    "vitest.config.ts",
}
SOURCE_DIRECTORIES = (
    "src",
    "public",
    "scripts",
    "tests",
    "licenses",
    "src-tauri/src",
    "src-tauri/tests",
    "src-tauri/capabilities",
    "src-tauri/permissions",
    "src-tauri/icons",
    "src-tauri/installer",
    # Voxelight Setup, the published installer, is built from this tree.
    "setup",
    # The patched lwjgl.dll builds the launcher embeds, and their sources.
    "third-party",
)
TAURI_FILES = ("Cargo.toml", "Cargo.lock", "app.manifest", "build.rs", "tauri.conf.json")
BLOCKED_PARTS = {".git", ".vs", "node_modules", "target", "dist", "releases", "_backup", "__pycache__", "secrets"}
# The only hidden file that ships. Any other dot name, at any depth, is local
# configuration: .cargo (may hold the build's keys), .env, .mcp.json, editor and
# tool folders.
ALLOWED_DOT_PARTS = {".gitignore"}
# tauri-build writes capability schemas here on every build; they are outputs.
GENERATED_DIRECTORIES = (("src-tauri", "gen"), ("setup", "src-tauri", "gen"))
BLOCKED_FILES = {
    "steve.png",
    "alex.png",
    "background-beams.tsx",
    "landscape.tsx",
    "settings.json",
    "accounts.json",
    "instances.json",
    "state.json",
    "agents.md",
    "claude.md",
}
# Files whose absence can break the release build, link, or its verification.
# Directory entries above still select the rest of the application and tests.
REQUIRED = ROOT_FILES | {f"src-tauri/{name}" for name in TAURI_FILES} | {
    "src/main.tsx",
    "src/app/App.tsx",
    "src/i18n/locales/zh-CN/settings.json",
    "src/i18n/locales/zh-TW/settings.json",
    "src/i18n/locales/en-US/settings.json",
    "src/i18n/locales/ja-JP/settings.json",
    "src/i18n/locales/ko-KR/settings.json",
    "src/i18n/locales/ru-RU/settings.json",
    "src/i18n/locales/es-ES/settings.json",
    "public/fonts/Doto-Black.woff2",
    "public/fonts/MiSans-Regular.woff2",
    "public/fonts/MiSans-Semibold.woff2",
    "licenses/fonts/Doto/OFL.txt",
    "licenses/fonts/MiSans/LICENSE.pdf",
    # src-tauri/src/lwjgl_patch.rs embeds these.
    "third-party/lwjgl/hashes.json",
    "third-party/lwjgl/licenses/LICENSE.md",
    "third-party/lwjgl/licenses/libffi_license.txt",
    "third-party/lwjgl/licenses/dyncall_license.txt",
    "third-party/lwjgl/windows-x64/3.2.1/lwjgl.dll",
    "third-party/lwjgl/windows-x64/3.2.2/lwjgl.dll",
    "third-party/lwjgl/windows-x64/3.3.1/lwjgl.dll",
    "third-party/lwjgl/windows-x64/3.3.2/lwjgl.dll",
    "third-party/lwjgl/windows-x64/3.3.3/lwjgl.dll",
    "src/components/WorldScene.tsx",
    "src-tauri/src/main.rs",
    "src-tauri/src/lib.rs",
    "src-tauri/tests/build_config.rs",
    "src-tauri/capabilities/default.json",
    "src-tauri/permissions/launcher.toml",
    "src-tauri/src/game_process.rs",
    "src-tauri/src/process_output.rs",
    "src-tauri/src/path_grants.rs",
    "src/lib/nativePaths.ts",
    "src-tauri/icons/32x32.png",
    "src-tauri/icons/128x128.png",
    "src-tauri/icons/icon.ico",
    "src-tauri/installer/windows/installer.nsi",
    "src-tauri/installer/windows/FileAssociation.nsh",
    "src-tauri/installer/windows/VoxelightPages.nsh",
    "src-tauri/installer/windows/VoxelightPalette.nsh",
    "src-tauri/installer/windows/utils.nsh",
    "src-tauri/installer/windows/languages/English.nsh",
    "src-tauri/installer/windows/languages/SimpChinese.nsh",
    "src-tauri/installer/windows/assets/MiSans-Regular.ttf",
    "src-tauri/installer/windows/assets/MiSans-Semibold.ttf",
    "src-tauri/installer/windows/assets/header.bmp",
    "src-tauri/installer/windows/assets/sidebar.bmp",
    "src-tauri/installer/windows/assets/scene.bmp",
    "src-tauri/installer/windows/assets/source/massif-dark.png",
    "src-tauri/installer/windows/assets/installer.ico",
    "src-tauri/installer/windows/assets/uninstaller.ico",
    "licenses/dependency-inventory.json",
    "scripts/build.ps1",
    "scripts/build-process-safety.ps1",
    "scripts/build-runtime.mjs",
    "scripts/check-binary-paths.mjs",
    "scripts/check-public-secrets.mjs",
    "scripts/installer-safety.ps1",
    "scripts/repair-build-integrity.ps1",
    "scripts/run-medium.mjs",
    "scripts/signing-receipt.mjs",
    "scripts/tauri.mjs",
    "tests/fixtures/skin64.png",
    # Voxelight Setup: everything `npm run setup:build` and the Setup Cargo
    # build in scripts/build.ps1 read, plus the Setup i18n check.
    "setup/index.html",
    "setup/vitest.config.ts",
    "setup/scripts/check-i18n.mjs",
    "setup/src/main.tsx",
    "setup/src/App.tsx",
    "setup/src/setupApi.ts",
    "setup/src/setup.css",
    "setup/src/i18n/index.ts",
    "setup/src/i18n/locales/zh-CN.json",
    "setup/src/i18n/locales/zh-TW.json",
    "setup/src/i18n/locales/en-US.json",
    "setup/src/i18n/locales/ja-JP.json",
    "setup/src/i18n/locales/ko-KR.json",
    "setup/src/i18n/locales/ru-RU.json",
    "setup/src/i18n/locales/es-ES.json",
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


def allowed(path: Path) -> bool:
    parts = tuple(part.lower() for part in path.relative_to(ROOT).parts)
    lower = parts[-1]
    if any(part in BLOCKED_PARTS for part in parts):
        return False
    if any(part.startswith(".") and part not in ALLOWED_DOT_PARTS for part in parts):
        return False
    if any(parts[:len(prefix)] == prefix for prefix in GENERATED_DIRECTORIES):
        return False
    is_locale = parts[:3] == ("src", "i18n", "locales")
    if (lower in BLOCKED_FILES and not is_locale) or path.suffix.lower() in {".log", ".tmp", ".part", ".key", ".pem", ".p12", ".pfx", ".obj", ".dpapi"}:
        return False
    if parts[:3] == ("public", "assets", "skins"):
        return False
    return path.is_file() and not path.is_symlink()


def git_files():
    """The files Git tracks or would add, or None outside a checkout of this project.

    An ignored file (a local profile under tests/, a Cargo config) is nobody's
    source, and the public secrets guard never looks at it, so it must not ship.
    """
    def git(*arguments):
        try:
            result = subprocess.run(["git", *arguments], cwd=ROOT, capture_output=True)
        except OSError:
            return None
        return result.stdout.decode("utf-8") if result.returncode == 0 else None

    top = git("rev-parse", "--show-toplevel")
    if top is None or Path(top.strip()).resolve() != ROOT:
        # An extracted source archive, possibly inside some other checkout.
        if (ROOT / ".git").exists():
            raise RuntimeError("This is a Git checkout, but Git cannot list its files")
        return None
    listed = git("ls-files", "-co", "--exclude-standard", "-z")
    if listed is None:
        raise RuntimeError("Git cannot list the files of this checkout")
    return {Path(name) for name in listed.split("\0") if name}


def source_files():
    selected = set()
    for name in ROOT_FILES:
        path = ROOT / name
        if allowed(path):
            selected.add(path.relative_to(ROOT))
    for name in TAURI_FILES:
        path = ROOT / "src-tauri" / name
        if allowed(path):
            selected.add(path.relative_to(ROOT))
    for directory in SOURCE_DIRECTORIES:
        base = ROOT / directory
        if not base.is_dir():
            continue
        for path in base.rglob("*"):
            if allowed(path):
                selected.add(path.relative_to(ROOT))
    for path in (ROOT / "docs").rglob("*.md"):
        if allowed(path):
            selected.add(path.relative_to(ROOT))
    # The images the READMEs show (the public guard allows media there).
    for path in (ROOT / "docs" / "images").rglob("*"):
        if path.suffix.lower() in {".png", ".webp"} and allowed(path):
            selected.add(path.relative_to(ROOT))
    known = git_files()
    if known is not None:
        selected &= known
    missing = REQUIRED.difference(path.as_posix() for path in selected)
    if missing:
        raise RuntimeError(f"Required source files are missing: {sorted(missing)}")
    version = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))["version"]
    for path in (ROOT / "docs" / "screenshots" / version).rglob("*.png"):
        relative = path.relative_to(ROOT)
        if allowed(path) and (known is None or relative in known):
            selected.add(relative)
    return sorted(selected, key=lambda path: path.as_posix())


def git_origin():
    """The commit and tree this archive comes from, and whether the checkout had changes.

    An extracted archive is not a Git checkout, so all three are None there.
    """
    def git(*args):
        return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()
    try:
        return {"commit": git("rev-parse", "HEAD"), "tree": git("rev-parse", "HEAD^{tree}"), "dirty": bool(git("status", "--porcelain"))}
    except (OSError, subprocess.CalledProcessError):
        return {"commit": None, "tree": None, "dirty": None}


def main():
    files = source_files()
    config = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    version = config["version"]
    package = json.loads((ROOT / "package.json").read_text(encoding="utf-8"))
    lock = json.loads((ROOT / "package-lock.json").read_text(encoding="utf-8"))
    cargo = (ROOT / "src-tauri/Cargo.toml").read_text(encoding="utf-8")
    cargo_version = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.MULTILINE)
    cargo_lock = (ROOT / "src-tauri/Cargo.lock").read_text(encoding="utf-8")
    cargo_lock_version = re.search(r'\[\[package\]\]\r?\nname = "voxelight-launcher"\r?\nversion = "([^"]+)"', cargo_lock)
    inventory = json.loads((ROOT / "licenses/dependency-inventory.json").read_text(encoding="utf-8"))
    if not cargo_version or not cargo_lock_version or {version, package["version"], lock["version"], lock["packages"][""]["version"], cargo_version.group(1), cargo_lock_version.group(1), inventory["version"]} != {version}:
        raise RuntimeError("Package, Cargo, Tauri, lockfile and license inventory versions must match")
    if package.get("license") != "GPL-3.0-only" or config["bundle"].get("license") != "GPL-3.0-only":
        raise RuntimeError("The source and bundle must declare GPL-3.0-only")
    parser = argparse.ArgumentParser(description="Package the GPL source corresponding to this checkout")
    parser.add_argument("--output", type=Path, default=ROOT / "releases" / version / f"VoxelightLauncher-{version}-source.zip")
    args = parser.parse_args()
    output = args.output.expanduser().resolve()
    if output.suffix.lower() != ".zip":
        raise RuntimeError("The source archive must be a .zip file")
    output.parent.mkdir(parents=True, exist_ok=True)
    manifest = {
        "project": "Voxelight Launcher",
        "version": version,
        "license": "GPL-3.0-only",
        **git_origin(),
        "files": [
            {
                "path": path.as_posix(),
                "bytes": (ROOT / path).stat().st_size,
                "sha256": hashlib.sha256((ROOT / path).read_bytes()).hexdigest(),
            }
            for path in files
        ],
    }
    prefix = f"VoxelightLauncher-{version}"
    temporary = output.with_suffix(".zip.tmp")
    with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for path in files:
            info = zipfile.ZipInfo(f"{prefix}/{path.as_posix()}", (1980, 1, 1, 0, 0, 0))
            info.external_attr = 0o100644 << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, (ROOT / path).read_bytes())
        info = zipfile.ZipInfo(f"{prefix}/SOURCE_MANIFEST.json", (1980, 1, 1, 0, 0, 0))
        info.external_attr = 0o100644 << 16
        info.compress_type = zipfile.ZIP_DEFLATED
        archive.writestr(info, json.dumps(manifest, ensure_ascii=False, indent=2).encode("utf-8"))
    with zipfile.ZipFile(temporary) as archive:
        if archive.testzip() is not None:
            raise RuntimeError("Source archive CRC validation failed")
        names = archive.namelist()
        if len(names) != len(files) + 1:
            raise RuntimeError("Source archive contains an unexpected file count")
        for name in names:
            path = PurePosixPath(name)
            if path.is_absolute() or ".." in path.parts or not name.startswith(f"{prefix}/"):
                raise RuntimeError(f"Unsafe archive path: {name}")
        embedded = json.loads(archive.read(f"{prefix}/SOURCE_MANIFEST.json"))
        for entry in embedded["files"]:
            contents = archive.read(f"{prefix}/{entry['path']}")
            if len(contents) != entry["bytes"] or hashlib.sha256(contents).hexdigest() != entry["sha256"]:
                raise RuntimeError(f"Source archive hash mismatch: {entry['path']}")
        if archive.read(f"{prefix}/LICENSE") != (ROOT / "LICENSE").read_bytes():
            raise RuntimeError("The archive GPL text differs from the checkout")
    temporary.replace(output)
    print(json.dumps({
        "archive": str(output),
        "files": len(files) + 1,
        "bytes": output.stat().st_size,
        "sha256": hashlib.sha256(output.read_bytes()).hexdigest(),
    }, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
