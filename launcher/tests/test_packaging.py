"""Packaging, policy-compliance, and static hygiene tests for VIctory Launcher."""

from __future__ import annotations

import ast
import json
import py_compile
import re
import unittest
from pathlib import Path

LAUNCHER_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = LAUNCHER_ROOT.parent

# Mirrors xtask/src/policy.rs ALLOWED_EXTENSIONS & ALLOWED_NAMES so commits pass `cargo xtask policy`.
ALLOWED_EXTENSIONS = {
    "rs", "toml", "md", "txt", "lock", "yml", "yaml", "json", "hlsl", "hlsli",
    "ps1", "cmd", "sh", "patch", "html", "conf", "default", "c", "py",
}
ALLOWED_NAMES = {
    ".gitignore", ".gitattributes", ".editorconfig", ".victory-root",
    "pre-commit", "LICENSE", "LICENSE-MIT", "LICENSE-APACHE",
}


class PackagingAndPolicyTests(unittest.TestCase):
    def test_all_python_modules_compile_cleanly(self) -> None:
        py_files = list(LAUNCHER_ROOT.rglob("*.py"))
        self.assertGreaterEqual(len(py_files), 15)
        for py_file in py_files:
            py_compile.compile(str(py_file), doraise=True)

    def test_core_modules_never_import_gi(self) -> None:
        core_dir = LAUNCHER_ROOT / "victory_launcher" / "core"
        for py_file in core_dir.glob("*.py"):
            tree = ast.parse(py_file.read_text(encoding="utf-8"), filename=str(py_file))
            for node in ast.walk(tree):
                if isinstance(node, ast.Import):
                    for alias in node.names:
                        self.assertNotEqual(alias.name.split(".")[0], "gi", f"{py_file} imports gi")
                elif isinstance(node, ast.ImportFrom) and node.module:
                    self.assertNotEqual(node.module.split(".")[0], "gi", f"{py_file} imports gi")

    def test_flatpak_manifest_is_valid_json_with_required_host_permissions(self) -> None:
        manifest_path = (
            LAUNCHER_ROOT / "flatpak" / "io.github.tim_van_oudheusden.Xmemlauncher.json"
        )
        data = json.loads(manifest_path.read_text(encoding="utf-8"))
        self.assertEqual(data["id"], "io.github.tim_van_oudheusden.Xmemlauncher")
        self.assertEqual(data["command"], "xmemlauncher")
        self.assertEqual(data["runtime"], "org.gnome.Platform")
        self.assertEqual(data["runtime-version"], "51")
        self.assertEqual(data["sdk"], "org.gnome.Sdk")
        finish_args = set(data["finish-args"])
        self.assertIn("--talk-name=org.freedesktop.Flatpak", finish_args)
        self.assertIn("--filesystem=host", finish_args)
        self.assertIn("--share=network", finish_args)

        desktop_txt = (LAUNCHER_ROOT / "data" / "desktop.txt").read_text(encoding="utf-8")
        self.assertIn("Name=Xmemlauncher\n", desktop_txt)
        self.assertIn("Exec=xmemlauncher\n", desktop_txt)
        self.assertIn("[Desktop Action Play]\n", desktop_txt)
        self.assertIn("Exec=xmemlauncher --play", desktop_txt)

        metainfo_txt = (LAUNCHER_ROOT / "data" / "metainfo.xml.txt").read_text(encoding="utf-8")
        self.assertIn("<name>Xmemlauncher</name>", metainfo_txt)

        from victory_launcher import config as launcher_config

        build_py = (LAUNCHER_ROOT / "build_flatpak.py").read_text(encoding="utf-8")
        self.assertIn(f'VERSION = "{launcher_config.VERSION}"', build_py)

    def test_launcher_files_comply_with_repo_asset_policy(self) -> None:
        files = [REPO_ROOT / "install-launcher.sh", REPO_ROOT / "install.sh"]
        for path in LAUNCHER_ROOT.rglob("*"):
            if not path.is_file():
                continue
            if "__pycache__" in path.parts or ".pytest_cache" in path.parts:
                continue
            files.append(path)

        for path in files:
            ext = path.name.rsplit(".", 1)[-1].lower() if "." in path.name else ""
            allowed = path.name in ALLOWED_NAMES or ext in ALLOWED_EXTENSIONS
            self.assertTrue(allowed, f"{path} has disallowed name/extension")
            raw = path.read_bytes()
            self.assertLessEqual(len(raw), 640 * 1024, f"{path} exceeds 640 KiB policy limit")
            self.assertNotIn(b"\x00", raw, f"{path} contains NUL bytes")
            # Check no >512 char base64/hex payload runs (xtask/src/policy.rs).
            longest = max(
                (len(m.group(0)) for m in re.finditer(rb"[A-Za-z0-9+/=]+", raw)),
                default=0,
            )
            self.assertLessEqual(longest, 512, f"{path} contains {longest}-char encoded run")

    def test_launcher_markdown_introduces_no_fake_victory_switches(self) -> None:
        md_text = (LAUNCHER_ROOT / "README.md").read_text(encoding="utf-8")
        found = re.findall(r"VICTORY_[A-Z0-9_]+", md_text)
        # Filter out trailing underscores just like xtask/src/switches.rs
        cleaned = [s.rstrip("_") for s in found if s.rstrip("_") != "VICTORY"]
        self.assertEqual(cleaned, [], f"Unexpected VICTORY_* names in launcher/README.md: {cleaned}")


if __name__ == "__main__":
    unittest.main()
