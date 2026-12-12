"""Unit tests for non-destructive git update checking and fast-forward safety."""

from __future__ import annotations

import unittest
from datetime import UTC, datetime
from pathlib import Path

from victory_launcher.core import updates
from victory_launcher.core.updates import (
    UpdateState,
    can_safely_fast_forward,
    classify_update_check,
    diagnostic_update_warning,
    parse_ls_remote_sha,
    parse_upstream_ref,
    should_recheck_updates_after_scope_change,
)


class UpdatesTests(unittest.TestCase):
    def test_parse_upstream_and_ls_remote(self) -> None:
        self.assertEqual(parse_upstream_ref("origin/rdna2-3"), ("origin", "rdna2-3"))
        self.assertEqual(parse_upstream_ref("fork/feat/launcher"), ("fork", "feat/launcher"))
        self.assertIsNone(parse_upstream_ref(""))

        sample = (
            "b2d84cc5de5ffb308972f40aca62b29ea48d0a7d\trefs/heads/rdna2-3\n"
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\trefs/heads/main\n"
        )
        self.assertEqual(
            parse_ls_remote_sha(sample, "rdna2-3"),
            "b2d84cc5de5ffb308972f40aca62b29ea48d0a7d",
        )

    def test_classify_states(self) -> None:
        now = datetime(2026, 12, 5, 20, 0, tzinfo=UTC)
        sha_a = "b2d84cc5de5ffb308972f40aca62b29ea48d0a7d"
        sha_b = "1234567890abcdef1234567890abcdef12345678"

        up = classify_update_check(
            local_sha=sha_a,
            local_branch="main",
            tracking_ref="fork/main",
            remote_sha=sha_a,
            ls_remote_ok=True,
            checked_at=now,
        )
        self.assertEqual(up.state, UpdateState.UP_TO_DATE)
        self.assertIn("b2d84cc", up.message)

        behind = classify_update_check(
            local_sha=sha_a,
            local_branch="main",
            tracking_ref="origin/rdna2-3",
            remote_sha=sha_b,
            ls_remote_ok=True,
            checked_at=now,
        )
        self.assertEqual(behind.state, UpdateState.UPDATE_AVAILABLE)
        self.assertIn("b2d84cc", behind.message)
        self.assertIn("1234567", behind.message)

        ahead = classify_update_check(
            local_sha=sha_a,
            local_branch="feat/launcher",
            tracking_ref="fork/main",
            remote_sha=sha_b,
            ls_remote_ok=True,
            remote_is_ancestor_of_local=True,
            checked_at=now,
        )
        self.assertEqual(ahead.state, UpdateState.LOCAL_AHEAD)

        offline = classify_update_check(
            local_sha=sha_a,
            local_branch="main",
            tracking_ref="fork/main",
            remote_sha="",
            ls_remote_ok=False,
            ls_remote_error="fatal: unable to access 'https://github.com/...': Could not resolve host: github.com",
            checked_at=now,
        )
        self.assertEqual(offline.state, UpdateState.OFFLINE)

    def test_can_safely_fast_forward(self) -> None:
        ok, _ = can_safely_fast_forward("?? local_notes.txt\n")
        self.assertTrue(ok)
        ok_dirty, msg = can_safely_fast_forward(" M README.md\n?? notes.txt\n")
        self.assertFalse(ok_dirty)
        self.assertIn("1 modified", msg)

    def test_no_periodic_update_poll_and_scope_exit_recheck(self) -> None:
        self.assertFalse(hasattr(updates, "UPDATE_CHECK_INTERVAL_SECS"))
        window_py = (
            Path(__file__).resolve().parents[1] / "victory_launcher" / "ui" / "window.py"
        ).read_text(encoding="utf-8")
        self.assertNotIn("_on_periodic_update_tick", window_py)
        self.assertNotIn("_on_hourly_update_tick", window_py)
        self.assertNotIn("UPDATE_CHECK_INTERVAL_SECS", window_py)
        self.assertNotIn("HOURLY_UPDATE_INTERVAL_SECS", window_py)
        self.assertFalse(should_recheck_updates_after_scope_change([], []))
        self.assertFalse(should_recheck_updates_after_scope_change([], ["um-play-1.scope"]))
        self.assertFalse(
            should_recheck_updates_after_scope_change(["um-play-1.scope"], ["um-play-1.scope"])
        )
        self.assertTrue(should_recheck_updates_after_scope_change(["um-play-1.scope"], []))

    def test_diagnostic_update_warning(self) -> None:
        self.assertEqual(diagnostic_update_warning(None), "")
        sha_a = "e18a55b55f5f12b4eb6ef29e3d141aa9f74bd617"
        sha_b = "b2144a8000000000000000000000000000000000"
        up = classify_update_check(
            local_sha=sha_b,
            local_branch="main",
            tracking_ref="origin/main",
            remote_sha=sha_b,
            ls_remote_ok=True,
        )
        self.assertEqual(diagnostic_update_warning(up), "")

        behind = classify_update_check(
            local_sha=sha_a,
            local_branch="main",
            tracking_ref="origin/main",
            remote_sha=sha_b,
            ls_remote_ok=True,
        )
        warning = diagnostic_update_warning(behind)
        self.assertIn("e18a55b", warning)
        self.assertIn("b2144a8", warning)
        self.assertIn("origin/main", warning)


if __name__ == "__main__":
    unittest.main()
