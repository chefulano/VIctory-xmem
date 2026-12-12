"""Shader & Pipeline Cache inspection and safe old-cache pruning page."""

from __future__ import annotations

from collections.abc import Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")

from gi.repository import Adw, Gtk

from victory_launcher.core.cache_status import CacheReport, format_bytes
from victory_launcher.core.readiness import BinaryStatus
from victory_launcher.ui.markup import esc, make_action_row
from victory_launcher.ui.responsive import ResponsivePage


class CachePage(Gtk.Box):
    """Displays binary freshness, shader translation status, and pipeline cache folders."""

    def __init__(
        self,
        *,
        on_prune_clicked: Callable[[], None],
        on_run_shaders: Callable[[], None],
        on_run_warm: Callable[[], None],
        on_refresh: Callable[[], None],
    ) -> None:
        super().__init__(orientation=Gtk.Orientation.VERTICAL, vexpand=True, hexpand=True)
        self._on_prune_clicked = on_prune_clicked
        self._folder_rows: list[Gtk.Widget] = []
        self._game_running = False
        self._report: CacheReport | None = None

        page = ResponsivePage()
        self.append(page)

        # --- Status Overview ---
        overview = Adw.PreferencesGroup(
            title=esc("Build & Cache Health"),
            description="Overview of victory.exe, translated shaders, and warmed native pipelines.",
        )
        refresh_btn = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Rescan Caches", valign=Gtk.Align.CENTER)
        refresh_btn.add_css_class("flat")
        refresh_btn.connect("clicked", lambda _b: on_refresh())
        overview.set_header_suffix(refresh_btn)

        self._binary_row = make_action_row("VIctory Binary (victory.source)", "Scanning…")
        self._binary_pill = Gtk.Label(label="…", valign=Gtk.Align.CENTER)
        self._binary_pill.add_css_class("status-pill")
        self._binary_row.add_suffix(self._binary_pill)
        overview.add(self._binary_row)

        self._shaders_row = make_action_row("Translated Shaders", "Scanning…")
        shaders_btn = Gtk.Button(label="Run Shaders", valign=Gtk.Align.CENTER)
        shaders_btn.connect("clicked", lambda _b: on_run_shaders())
        self._shaders_row.add_suffix(shaders_btn)
        overview.add(self._shaders_row)

        self._warm_row = make_action_row("Pipeline Warming Status", "Scanning…")
        warm_btn = Gtk.Button(label="Run Warm", valign=Gtk.Align.CENTER)
        warm_btn.connect("clicked", lambda _b: on_run_warm())
        self._warm_row.add_suffix(warm_btn)
        overview.add(self._warm_row)

        self._files_row = make_action_row("Pipeline Catalog & Tracking Files", "Scanning…")
        overview.add(self._files_row)
        page.add(overview)

        # --- Pipeline Cache Folders List + Prune Action ---
        self._folders_group = Adw.PreferencesGroup(
            title="Pipeline Cache Folders (local/cache/pipelines/)",
            description=(
                "Each Mesa/shader revision stores 7–8 GiB of compiled pipelines. The active folder is always protected "
                "and cannot be pruned."
            ),
        )
        self._prune_btn = Gtk.Button(label="Prune Old Caches…", valign=Gtk.Align.CENTER)
        self._prune_btn.add_css_class("destructive-action")
        self._prune_btn.set_sensitive(False)
        self._prune_btn.connect("clicked", lambda _b: self._on_prune_clicked())
        self._folders_group.set_header_suffix(self._prune_btn)
        page.add(self._folders_group)

    def set_scanning(self) -> None:
        self._shaders_row.set_subtitle("Scanning local/cache/shaders/…")
        self._warm_row.set_subtitle("Scanning local/cache/pipelines/…")

    def set_game_running(self, running: bool) -> None:
        self._game_running = running
        self._refresh_prune_button()

    def update_status(self, binary: BinaryStatus | None, report: CacheReport | None) -> None:
        self._report = report

        # Binary status
        for cls in ("pill-ok", "pill-error", "pill-warning", "pill-neutral"):
            self._binary_pill.remove_css_class(cls)
        if binary is None or not binary.exists:
            self._binary_row.set_subtitle("victory.exe not found — run Build VIctory in Prepare & Build.")
            self._binary_pill.set_label("Not Built")
            self._binary_pill.add_css_class("pill-error")
        elif binary.is_stale:
            self._binary_row.set_subtitle(
                f"Stale build ({binary.built_source_id or 'none'} ≠ HEAD {binary.expected_source_id}). Rebuild needed."
            )
            self._binary_pill.set_label("Outdated")
            self._binary_pill.add_css_class("pill-warning")
        else:
            self._binary_row.set_subtitle(
                f"Matches HEAD ({binary.built_source_id or binary.profile}) · {binary.exe_path}"
            )
            self._binary_pill.set_label("Up to Date")
            self._binary_pill.add_css_class("pill-ok")

        for old in self._folder_rows:
            self._folders_group.remove(old)
        self._folder_rows.clear()

        if report is None:
            self._shaders_row.set_subtitle("Repository not configured.")
            self._warm_row.set_subtitle("Repository not configured.")
            self._files_row.set_subtitle("—")
            self._refresh_prune_button()
            return

        # Shaders
        ks_info = (
            f"known-shaders.bin: {format_bytes(report.known_shaders_bytes)}"
            if report.known_shaders_exists
            else "known-shaders.bin not present yet"
        )
        self._shaders_row.set_subtitle(
            f"{report.shader_file_count:,} translated files ({format_bytes(report.shader_bytes)}) · {ks_info}"
        )

        # Warm summary
        active = report.active_folder
        if active is not None:
            self._warm_row.set_subtitle(
                f"Active cache {active.key_hash}: {active.pso_count:,} compiled PSOs "
                f"({format_bytes(active.size_bytes)}) · {active.active_reason}"
            )
        else:
            self._warm_row.set_subtitle("No native-* pipeline cache folder exists yet.")

        # Catalog & marker files
        nid = "native-id.bin present" if report.native_id_exists else "native-id.bin missing"
        kp = (
            f"known-pipelines.bin {format_bytes(report.known_pipelines_bytes)}"
            if report.known_pipelines_exists
            else "known-pipelines.bin missing"
        )
        self._files_row.set_subtitle(
            f"{nid} · {kp} · warm-done: {report.warm_done_lines:,} · "
            f"warm-bad: {report.warm_bad_lines:,} · warm-refused: {report.warm_refused_lines:,}"
        )

        # Folders list
        if not report.pipeline_folders:
            empty_row = make_action_row(
                "No Pipeline Cache Folders Found",
                "Run './run.sh warm' or start the game once to populate local/cache/pipelines/.",
            )
            self._folders_group.add(empty_row)
            self._folder_rows.append(empty_row)
        else:
            for folder in report.pipeline_folders:
                subtitle = (
                    f"{format_bytes(folder.size_bytes)} · {folder.pso_count:,} PSOs · "
                    f"Modified {folder.last_modified_iso}"
                )
                if folder.is_protected and folder.protected_reason:
                    subtitle = f"{subtitle} · {folder.protected_reason}"
                row = make_action_row(folder.name, subtitle)
                row.set_subtitle_selectable(True)
                if folder.is_active:
                    badge_label = "Active · Protected"
                    badge_cls = "pill-ok"
                elif folder.is_protected:
                    badge_label = "Protected"
                    badge_cls = "pill-ok"
                else:
                    badge_label = "Old Cache"
                    badge_cls = "pill-warning"
                badge = Gtk.Label(label=badge_label, valign=Gtk.Align.CENTER)
                badge.add_css_class("status-pill")
                badge.add_css_class(badge_cls)
                row.add_suffix(badge)
                self._folders_group.add(row)
                self._folder_rows.append(row)

        self._refresh_prune_button()

    def _refresh_prune_button(self) -> None:
        if self._report is None:
            self._prune_btn.set_sensitive(False)
            self._prune_btn.set_label("Prune Old Caches…")
            return
        prunable = self._report.prunable_folders
        if not prunable:
            self._prune_btn.set_sensitive(False)
            self._prune_btn.set_label("No Old Caches to Prune")
            self._prune_btn.set_tooltip_text("Only your active and protected pipeline cache folders are on disk.")
        elif self._game_running:
            self._prune_btn.set_sensitive(False)
            self._prune_btn.set_label("Stop Game to Prune")
            self._prune_btn.set_tooltip_text("Pruning is disabled while the game or pipeline warming is running.")
        else:
            self._prune_btn.set_sensitive(True)
            self._prune_btn.set_label(f"Prune {len(prunable)} Old ({format_bytes(self._report.prunable_bytes)})…")
            self._prune_btn.set_tooltip_text("Remove old unused pipeline caches while keeping the active folder safe.")
