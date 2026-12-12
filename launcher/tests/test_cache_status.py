"""Unit tests for shader/pipeline cache inspection and active-folder protection in pruner."""

from __future__ import annotations

import os
import tempfile
import unittest
from pathlib import Path

from victory_launcher.core.cache_status import (
    inspect_cache,
    prune_old_pipeline_caches,
)


class CacheStatusTests(unittest.TestCase):
    def _make_native_folder(
        self,
        pipelines_dir: Path,
        name: str,
        *,
        pso_count: int,
        mtime: float,
    ) -> Path:
        folder = pipelines_dir / name
        sub = folder / "00"
        sub.mkdir(parents=True, exist_ok=True)
        for idx in range(pso_count):
            pso = sub / f"{idx:032x}.pso"
            pso.write_bytes(b"X" * 1024)
            os.utime(pso, (mtime, mtime))
        os.utime(sub, (mtime, mtime))
        os.utime(folder, (mtime, mtime))
        return folder

    def test_identifies_active_folder_and_prunes_only_old_caches(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            shaders_dir = repo / "local" / "cache" / "shaders" / "aa"
            shaders_dir.mkdir(parents=True)
            (shaders_dir / "shader1.dxil").write_bytes(b"S" * 4096)

            pipes = repo / "local" / "cache" / "pipelines"
            pipes.mkdir(parents=True)
            (pipes / "known-shaders.bin").write_bytes(b"K" * 2048)
            (pipes / "known-pipelines.bin").write_bytes(b"P" * 4096)
            (pipes / "native-id.bin").write_bytes(b"VKL" + b"\x00" * 53)
            (pipes / "warm-done.txt").write_text("abc 1\nabc 2\n", encoding="utf-8")
            (pipes / "warm-bad.txt").write_text("", encoding="utf-8")
            # Non-native directory like rectangle-stages must NEVER appear as prunable.
            (pipes / "rectangle-stages").mkdir()
            (pipes / "rectangle-stages" / "keep.dat").write_bytes(b"1234")

            old1 = self._make_native_folder(
                pipes,
                "native-shadow-bounds-1+cull-write-pages-1-1111111111111111",
                pso_count=3,
                mtime=1_700_000_000,
            )
            old2 = self._make_native_folder(
                pipes,
                "native-shadow-bounds-1+cull-write-pages-1-2222222222222222",
                pso_count=2,
                mtime=1_700_050_000,
            )
            active = self._make_native_folder(
                pipes,
                "native-shadow-bounds-1+cull-write-pages-1-d87097817fb30955",
                pso_count=5,
                mtime=1_700_100_000,
            )

            report = inspect_cache(repo)
            self.assertTrue(report.shaders_translated)
            self.assertTrue(report.pipelines_warmed)
            self.assertEqual(len(report.pipeline_folders), 3)
            self.assertIsNotNone(report.active_folder)
            assert report.active_folder is not None
            self.assertEqual(report.active_folder.name, active.name)
            self.assertEqual(report.active_folder.key_hash, "d87097817fb30955")
            self.assertEqual(report.active_folder.pso_count, 5)
            self.assertEqual({f.name for f in report.prunable_folders}, {old1.name, old2.name})
            self.assertEqual(report.prunable_bytes, 5 * 1024)

            # Attempting to explicitly prune the active folder MUST be refused!
            refused = prune_old_pipeline_caches(repo, folder_names=[active.name])
            self.assertEqual(refused.removed, ())
            self.assertTrue(active.is_dir())
            self.assertIn("Protected", refused.skipped[0][1])

            # Pruning while game is running MUST be refused!
            running_refused = prune_old_pipeline_caches(repo, game_running=True)
            self.assertEqual(running_refused.removed, ())
            self.assertTrue(old1.is_dir())

            # Normal prune deletes old1 and old2, preserves active and rectangle-stages.
            res = prune_old_pipeline_caches(repo)
            self.assertEqual(set(res.removed), {old1.name, old2.name})
            self.assertEqual(res.freed_bytes, 5 * 1024)
            self.assertFalse(old1.exists())
            self.assertFalse(old2.exists())
            self.assertTrue(active.is_dir())
            self.assertTrue((pipes / "rectangle-stages" / "keep.dat").is_file())

    def test_log_fingerprint_protects_matching_folder_even_if_older_mtime(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            pipes = repo / "local" / "cache" / "pipelines"
            pipes.mkdir(parents=True)
            run_dir = repo / "local" / "run"
            run_dir.mkdir(parents=True)
            (run_dir / "last.log").write_text(
                "99580 pipelines known, 99580 made before (aaaaaaaa11111111), 0 bad\n",
                encoding="utf-8",
            )
            self._make_native_folder(pipes, "native-rev-aaaaaaaa11111111", pso_count=4, mtime=1_700_000_000)
            self._make_native_folder(pipes, "native-rev-bbbbbbbb22222222", pso_count=1, mtime=1_700_200_000)

            report = inspect_cache(repo)
            assert report.active_folder is not None
            self.assertEqual(report.active_folder.key_hash, "aaaaaaaa11111111")

    def test_newer_warm_log_beats_older_last_log_and_ignores_prune_list(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            pipes = repo / "local" / "cache" / "pipelines"
            pipes.mkdir(parents=True)
            run_dir = repo / "local" / "run"
            run_dir.mkdir(parents=True)

            old_last = run_dir / "last.log"
            old_last.write_text(
                "99580 pipelines known, 99580 made before (aaaaaaaa11111111), 0 bad\n",
                encoding="utf-8",
            )
            os.utime(old_last, (1_700_000_000, 1_700_000_000))

            newer_warm = run_dir / "warm-test.log"
            newer_warm.write_text(
                "99872 pipelines known, 0 made before (bbbbbbbb22222222), 0 bad\n"
                "1 folders of pipelines of older keys are kept beside this one (native-rev-aaaaaaaa11111111)\n",
                encoding="utf-8",
            )
            os.utime(newer_warm, (1_700_100_000, 1_700_100_000))

            self._make_native_folder(pipes, "native-rev-aaaaaaaa11111111", pso_count=4, mtime=1_700_000_000)
            self._make_native_folder(pipes, "native-rev-bbbbbbbb22222222", pso_count=4, mtime=1_700_100_000)

            report = inspect_cache(repo)
            assert report.active_folder is not None
            self.assertEqual(report.active_folder.key_hash, "bbbbbbbb22222222")

    def test_refuses_path_traversal_and_symlinks(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            pipes = repo / "local" / "cache" / "pipelines"
            pipes.mkdir(parents=True)
            victim = repo / "important-dir"
            victim.mkdir()
            (victim / "save.txt").write_text("do not delete", encoding="utf-8")

            self._make_native_folder(pipes, "native-rev-active1111111111", pso_count=2, mtime=1_700_200_000)
            symlink_cache = pipes / "native-rev-symlink222222222"
            symlink_cache.symlink_to(victim)

            res = prune_old_pipeline_caches(
                repo,
                folder_names=["../important-dir", symlink_cache.name, "rectangle-stages"],
            )
            self.assertEqual(res.removed, ())
            self.assertTrue((victim / "save.txt").is_file())

    def test_protected_companion_hwrt_cache_is_never_pruned(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            pipes = repo / "local" / "cache" / "pipelines"
            pipes.mkdir(parents=True)
            std = self._make_native_folder(pipes, "native-rev-1111111111111111", pso_count=4, mtime=1_700_300_000)
            hwrt = self._make_native_folder(pipes, "native-rev-2222222222222222", pso_count=4, mtime=1_700_200_000)
            old = self._make_native_folder(pipes, "native-rev-3333333333333333", pso_count=2, mtime=1_700_100_000)

            protected = {
                std.name: "Standard cache for this checkout",
                hwrt.name: "HWRT cache for this checkout",
            }
            report = inspect_cache(repo, protected_folders=protected, preferred_active_folder=std.name)
            self.assertEqual({f.name for f in report.prunable_folders}, {old.name})
            self.assertEqual({f.name for f in report.protected_folders}, {std.name, hwrt.name})

            # Explicit attempt to delete protected HWRT cache must be refused.
            refused = prune_old_pipeline_caches(
                repo,
                folder_names=[hwrt.name],
                protected_folders=protected,
                preferred_active_folder=std.name,
            )
            self.assertEqual(refused.removed, ())
            self.assertTrue(hwrt.is_dir())
            self.assertIn("Protected", refused.skipped[0][1])

            # Normal prune deletes only the genuinely old cache.
            res = prune_old_pipeline_caches(
                repo,
                protected_folders=protected,
                preferred_active_folder=std.name,
            )
            self.assertEqual(res.removed, (old.name,))
            self.assertFalse(old.exists())
            self.assertTrue(std.is_dir())
            self.assertTrue(hwrt.is_dir())


if __name__ == "__main__":
    unittest.main()
