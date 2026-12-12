#!/usr/bin/env bash
# Install or update Xmemlauncher (native GNOME/Libadwaita Flatpak) for the current user.
#
# By default, downloads the prebuilt `.flatpak` bundle from GitHub Releases and verifies
# its SHA-256 checksum — only `flatpak` is required (no `flatpak-builder` and no GNOME SDK).
# Falls back to building from source automatically if offline and `flatpak-builder` is present.
#
# Safe for both fresh clones and existing checkouts after `git pull`:
#   - NEVER overwrites, edits, or creates `run.conf`.
#   - Updates an older Xmemlauncher in place (keeping its settings), whichever way it was
#     installed: an earlier bundle, a source build, a `master`-branch build, the old
#     `io.github.tim_van_oudheusden.VictoryLauncher` id, or a system-wide install.
#   - Records this repository path in `~/.config/xmemlauncher/launcher.json`
#     (migrating any prior `~/.config/victory-launcher/launcher.json` settings).
#   - Keeps staging/download artifacts under `${XDG_CACHE_HOME:-$HOME/.cache}/xmemlauncher-flatpak/`.
#
# Usage:
#   ./install-launcher.sh                      Download release bundle and install (no flatpak-builder needed)
#   ./install-launcher.sh --bundle <file>      Install from a local `.flatpak` bundle file
#   ./install-launcher.sh --from-source        Build locally from `launcher/` using `flatpak-builder`
#   ./install-launcher.sh --make-bundle [path] Build a distributable `.flatpak` bundle + `.sha256`
#   ./install-launcher.sh --repo <path>        Record a specific VIctory-xmem checkout path
#   ./install-launcher.sh --check              Verify prerequisites without modifying anything
#   ./install-launcher.sh --build-only         Test-build from source without installing
#   ./install-launcher.sh --uninstall          Remove the installed user Flatpak
set -euo pipefail

readonly APP_ID="io.github.tim_van_oudheusden.Xmemlauncher"
readonly LEGACY_APP_ID="io.github.tim_van_oudheusden.VictoryLauncher"
readonly APP_BRANCH="stable"
readonly RUNTIME_REF="org.gnome.Platform/x86_64/51"
readonly SDK_REF="org.gnome.Sdk/x86_64/51"
readonly FLATHUB_REPO="https://dl.flathub.org/repo/flathub.flatpakrepo"

readonly RELEASE_REPO="${XMEMLAUNCHER_RELEASE_REPO:-lobomfz/VIctory-xmem}"
readonly RELEASE_TAG="${XMEMLAUNCHER_RELEASE_TAG:-xmemlauncher-latest}"
readonly HOST_ARCH="$(uname -m)"
readonly BUNDLE_NAME="xmemlauncher-${HOST_ARCH}.flatpak"
readonly RELEASE_BASE_URL="https://github.com/${RELEASE_REPO}/releases/download/${RELEASE_TAG}"

REPO_ROOT="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
RECORD_REPO="$REPO_ROOT"
readonly MANIFEST="$REPO_ROOT/launcher/flatpak/${APP_ID}.json"
readonly CACHE_ROOT="${XDG_CACHE_HOME:-$HOME/.cache}/xmemlauncher-flatpak"
readonly BUILD_DIR="$CACHE_ROOT/build"
readonly STATE_DIR="$CACHE_ROOT/state"
readonly EXPORT_REPO="$CACHE_ROOT/repo"
readonly DOWNLOAD_DIR="$CACHE_ROOT/downloads"
readonly LAUNCHER_CONFIG_DIR="${HOME}/.config/xmemlauncher"
readonly LAUNCHER_CONFIG_FILE="${LAUNCHER_CONFIG_DIR}/launcher.json"
readonly LEGACY_CONFIG_FILE="${HOME}/.config/victory-launcher/launcher.json"

MODE="release"
LOCAL_BUNDLE=""
BUNDLE_OUT=""

while (($# > 0)); do
  case "$1" in
    --check) MODE="check" ;;
    --from-source) MODE="source" ;;
    --build-only) MODE="build-only" ;;
    --uninstall) MODE="uninstall" ;;
    --bundle)
      shift
      if (($# == 0)); then
        echo "--bundle requires a path to a .flatpak file" >&2
        exit 2
      fi
      MODE="bundle"
      LOCAL_BUNDLE="$1"
      ;;
    --make-bundle)
      MODE="make-bundle"
      if (($# > 1)) && [[ "$2" != --* ]]; then
        shift
        BUNDLE_OUT="$1"
      fi
      ;;
    --repo)
      shift
      if (($# == 0)); then
        echo "--repo requires a directory path" >&2
        exit 2
      fi
      RECORD_REPO="$(cd "$1" && pwd)"
      ;;
    -h|--help)
      sed -n '2,25s/^# \{0,1\}//p' "${BASH_SOURCE[0]}"
      exit 0
      ;;
    *)
      echo "Unknown option: $1 (try --help)" >&2
      exit 2
      ;;
  esac
  shift
done

if (( EUID == 0 )); then
  echo "Run ./install-launcher.sh as your normal user, not with sudo." >&2
  exit 1
fi

if [[ ! -f "$MANIFEST" ]] || [[ ! -f "$REPO_ROOT/run.sh" ]] || [[ ! -f "$REPO_ROOT/run.conf.default" ]]; then
  echo "Expected a valid VIctory-xmem repository at $REPO_ROOT." >&2
  exit 1
fi

if ! command -v flatpak >/dev/null 2>&1; then
  echo "Missing dependency: flatpak" >&2
  echo "  Fedora/Bazzite:  flatpak is pre-installed (or: sudo dnf install flatpak)" >&2
  echo "  Ubuntu/Debian:   sudo apt install flatpak" >&2
  echo "  Arch/CachyOS:    sudo pacman -S flatpak" >&2
  exit 1
fi

have_ref() {
  local ref="$1"
  flatpak info --user "$ref" >/dev/null 2>&1 || flatpak info --system "$ref" >/dev/null 2>&1
}

find_builder() {
  BUILDER_CMD=()
  if command -v flatpak-builder >/dev/null 2>&1; then
    BUILDER_CMD=(flatpak-builder)
    return 0
  elif flatpak info org.flatpak.Builder >/dev/null 2>&1; then
    BUILDER_CMD=(flatpak run org.flatpak.Builder)
    return 0
  fi
  return 1
}

require_builder() {
  if ! find_builder; then
    echo "Missing dependency: flatpak-builder (only needed for --from-source / --make-bundle)" >&2
    echo "Install it via your package manager or Flathub:" >&2
    echo "  Flatpak (any distro): flatpak install --user flathub org.flatpak.Builder" >&2
    echo "  Fedora:               sudo dnf install flatpak-builder" >&2
    echo "  Ubuntu/Debian:        sudo apt install flatpak-builder" >&2
    echo "  Arch/CachyOS:         sudo pacman -S flatpak-builder" >&2
    exit 1
  fi
}

download_file() {
  local url="$1"
  local dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 2 --connect-timeout 15 -o "$dest" "$url"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -T 15 -O "$dest" "$url"
  else
    echo "Neither curl nor wget is installed; cannot download release bundle." >&2
    return 1
  fi
}

download_release_bundle() {
  mkdir -p "$DOWNLOAD_DIR"
  local bundle_path="$DOWNLOAD_DIR/$BUNDLE_NAME"
  local sha_path="$DOWNLOAD_DIR/${BUNDLE_NAME}.sha256"
  local tmp_bundle="${bundle_path}.tmp"
  local tmp_sha="${sha_path}.tmp"

  rm -f "$tmp_bundle" "$tmp_sha"
  echo "Downloading prebuilt Xmemlauncher bundle ($RELEASE_TAG)…"
  if ! download_file "${RELEASE_BASE_URL}/${BUNDLE_NAME}" "$tmp_bundle"; then
    rm -f "$tmp_bundle"
    return 1
  fi
  if ! download_file "${RELEASE_BASE_URL}/${BUNDLE_NAME}.sha256" "$tmp_sha"; then
    rm -f "$tmp_bundle" "$tmp_sha"
    echo "Warning: checksum file missing for release bundle; refusing unverified download." >&2
    return 1
  fi

  mv -f "$tmp_bundle" "$bundle_path"
  mv -f "$tmp_sha" "$sha_path"

  if command -v sha256sum >/dev/null 2>&1; then
    if ! (cd "$DOWNLOAD_DIR" && sha256sum -c "${BUNDLE_NAME}.sha256" >/dev/null); then
      echo "Checksum verification failed for downloaded bundle!" >&2
      rm -f "$bundle_path" "$sha_path"
      return 1
    fi
    echo "SHA-256 checksum verified."
  fi

  DOWNLOADED_BUNDLE="$bundle_path"
  return 0
}

# Version of an installed Xmemlauncher ("" when none), e.g. `installed_version --user stable`.
installed_version() {
  local scope="$1" branch="$2" info
  # An absent ref is normal on a fresh install, including with pipefail.
  info="$(flatpak info "$scope" "${APP_ID}//${branch}" 2>/dev/null)" || return 0
  awk -F': *' '/^ *Version:/{print $2; exit}' <<< "$info"
}

# Version declared in this checkout's launcher/victory_launcher/config.py ("" if absent).
checkout_version() {
  local cfg="$REPO_ROOT/launcher/victory_launcher/config.py"
  [[ -f "$cfg" ]] || return 0
  awk -F'["'\'']' '/^VERSION[[:space:]]*=/{print $2; exit}' "$cfg"
}

# Version packed inside a `.flatpak` single-file bundle ("" if unreadable).
bundle_version() {
  local bundle_path="$1"
  [[ -f "$bundle_path" ]] || return 0
  command -v python3 >/dev/null 2>&1 || return 0
  python3 - "$bundle_path" <<'PY' 2>/dev/null || true
import lzma, re, sys
from pathlib import Path

data = Path(sys.argv[1]).read_bytes()
pos = data.find(b"\xfd7zXZ\x00")
if pos < 0:
    sys.exit(0)
dec = lzma.LZMADecompressor().decompress(data[pos:])
m = re.search(
    rb'APP_ID\s*=\s*"io\.github\.tim_van_oudheusden\.Xmemlauncher".{0,400}?VERSION\s*=\s*"([0-9][0-9A-Za-z.\-+]*)"',
    dec,
    re.S,
)
if m:
    print(m.group(1).decode("ascii", "ignore"))
    sys.exit(0)
releases = [x.decode("ascii", "ignore") for x in re.findall(rb'<release\s+version="([^"]+)"', dec)]
if releases:
    def key(v: str) -> tuple[int, ...]:
        nums = re.findall(r"\d+", v.split("+", 1)[0])
        return tuple(int(n) for n in nums[:4]) or (0,)
    print(max(releases, key=key))
PY
}

# Return 0 when numeric version $1 is strictly older than $2 (e.g. 0.1.0 < 0.2.0).
version_is_older() {
  local a="$1" b="$2"
  [[ -n "$a" && -n "$b" ]] || return 1
  if command -v python3 >/dev/null 2>&1; then
    python3 - "$a" "$b" <<'PY'
import re, sys
def vt(v: str) -> tuple[int, ...]:
    nums = re.findall(r"\d+", v.split("+", 1)[0])
    return tuple(int(n) for n in nums[:4]) or (0,)
sys.exit(0 if vt(sys.argv[1]) < vt(sys.argv[2]) else 1)
PY
    return $?
  fi
  [[ "$a" != "$b" && "$(printf '%s\n%s\n' "$a" "$b" | sort -V | head -n1)" == "$a" ]]
}

# What is installed before this run, so the end can say "updated from X to Y".
PREVIOUS_VERSION=""
detect_previous_install() {
  local v
  for ref in "--user stable" "--user master" "--system stable" "--system master"; do
    # shellcheck disable=SC2086
    v="$(installed_version $ref)"
    if [[ -n "$v" ]]; then
      PREVIOUS_VERSION="$v"
      return 0
    fi
    # shellcheck disable=SC2086
    if flatpak info ${ref% *} "${APP_ID}//${ref#* }" >/dev/null 2>&1; then
      PREVIOUS_VERSION="(unknown version)"
      return 0
    fi
  done
  if flatpak info --user "$LEGACY_APP_ID" >/dev/null 2>&1 || flatpak info --system "$LEGACY_APP_ID" >/dev/null 2>&1; then
    PREVIOUS_VERSION="(VictoryLauncher)"
  fi
}

cleanup_legacy_installs() {
  if flatpak info --user "$LEGACY_APP_ID" >/dev/null 2>&1; then
    echo "Removing previous $LEGACY_APP_ID user Flatpak…"
    flatpak uninstall --user -y "$LEGACY_APP_ID" || true
  fi
  # Older instructions installed system-wide; that copy would shadow nothing but would stay
  # outdated in the app menu. Removing it asks for your password through polkit.
  local sys_ref
  for sys_ref in "$LEGACY_APP_ID" "$APP_ID"; do
    if flatpak info --system "$sys_ref" >/dev/null 2>&1; then
      echo "Removing older system-wide $sys_ref (you may be asked for your password)…"
      if ! flatpak uninstall --system -y "$sys_ref"; then
        echo "Warning: could not remove the system-wide $sys_ref. Remove it later with:" >&2
        echo "  flatpak uninstall --system $sys_ref" >&2
      fi
    fi
  done
  # Clean up any prior source build on the `master` branch so only `stable` remains.
  if flatpak info --user "${APP_ID}//master" >/dev/null 2>&1; then
    echo "Removing previous ${APP_ID}//master user Flatpak…"
    flatpak uninstall --user -y "${APP_ID}//master" || true
  fi
}

install_from_bundle() {
  local bundle_path="$1"
  if [[ ! -f "$bundle_path" ]]; then
    echo "Bundle file not found: $bundle_path" >&2
    exit 1
  fi

  if ! have_ref "$RUNTIME_REF"; then
    echo "Ensuring Flathub user remote is configured (for GNOME 51 runtime)…"
    flatpak remote-add --user --if-not-exists flathub "$FLATHUB_REPO"
  fi

  cleanup_legacy_installs

  # `--reinstall` replaces an existing install of the same ref in one step (an older bundle,
  # a source build) and keeps the app's data. Flatpak versions without it, or an install it
  # refuses to replace, fall back to uninstall + install.
  if flatpak info --user "${APP_ID}//${APP_BRANCH}" >/dev/null 2>&1; then
    echo "Updating the installed ${APP_ID}//${APP_BRANCH}…"
  else
    echo "Installing $APP_ID from bundle…"
  fi
  local install_args=(--user -y)
  if have_ref "$RUNTIME_REF"; then
    install_args+=(--no-deps)
  fi
  if ! flatpak install "${install_args[@]}" --reinstall "$bundle_path"; then
    echo "Retrying as uninstall + install…"
    flatpak uninstall --user -y "${APP_ID}//${APP_BRANCH}" >/dev/null 2>&1 || true
    flatpak install "${install_args[@]}" "$bundle_path"
  fi
}

build_from_source_install() {
  require_builder
  mkdir -p "$CACHE_ROOT"

  local builder_args=(
    --force-clean
    --disable-rofiles-fuse
    --default-branch="$APP_BRANCH"
    --state-dir="$STATE_DIR"
  )
  if ! have_ref "$RUNTIME_REF" || ! have_ref "$SDK_REF"; then
    echo "Ensuring Flathub remote and GNOME 51 runtime/SDK are installed…"
    flatpak remote-add --user --if-not-exists flathub "$FLATHUB_REPO"
    builder_args+=(--install-deps-from=flathub)
  fi

  cleanup_legacy_installs
  echo "Building and installing $APP_ID from source for user…"
  "${BUILDER_CMD[@]}" --user --install -y "${builder_args[@]}" "$BUILD_DIR" "$MANIFEST"
}

finalize_install() {
  # Record this repository checkout in ~/.config/xmemlauncher/launcher.json,
  # migrating any prior settings from ~/.config/victory-launcher/launcher.json cleanly.
  mkdir -p "$LAUNCHER_CONFIG_DIR"
  python3 - "$LAUNCHER_CONFIG_FILE" "$LEGACY_CONFIG_FILE" "$RECORD_REPO" <<'PY'
import json
import os
import sys
from pathlib import Path

cfg_path = Path(sys.argv[1])
legacy_path = Path(sys.argv[2])
repo_root = sys.argv[3]

data = {}
source = cfg_path if cfg_path.is_file() else (legacy_path if legacy_path.is_file() else None)
if source is not None:
    try:
        loaded = json.loads(source.read_text(encoding="utf-8"))
        if isinstance(loaded, dict):
            data = loaded
    except (OSError, json.JSONDecodeError):
        data = {}

data["repo_path"] = repo_root
tmp = cfg_path.with_suffix(".json.tmp")
tmp.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
os.replace(tmp, cfg_path)
PY

  # Refresh desktop database & icon cache if tools are installed.
  local export_share="${XDG_DATA_HOME:-$HOME/.local/share}/flatpak/exports/share"
  if command -v update-desktop-database >/dev/null 2>&1 && [[ -d "$export_share/applications" ]]; then
    update-desktop-database "$export_share/applications" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1 && [[ -d "$export_share/icons/hicolor" ]]; then
    gtk-update-icon-cache -q -t -f "$export_share/icons/hicolor" >/dev/null 2>&1 || true
  fi

  local now_version
  now_version="$(installed_version --user "$APP_BRANCH")"
  echo
  if [[ -n "$PREVIOUS_VERSION" && -n "$now_version" && "$PREVIOUS_VERSION" != "$now_version" ]]; then
    echo "Xmemlauncher updated from $PREVIOUS_VERSION to $now_version."
    echo "  If it is open, close and reopen it to use the new version."
  elif [[ -n "$PREVIOUS_VERSION" ]]; then
    echo "Xmemlauncher reinstalled${now_version:+ ($now_version)}."
  else
    echo "Xmemlauncher ${now_version:+$now_version }installed successfully!"
  fi
  echo "  Repository recorded: $RECORD_REPO"
  echo "  Run from app menu:   Xmemlauncher"
  echo "  Or from terminal:    flatpak run --user $APP_ID"
}

if [[ "$MODE" == "uninstall" ]]; then
  echo "Uninstalling $APP_ID (user installation)…"
  flatpak uninstall --user -y "$APP_ID" || true
  cleanup_legacy_installs
  echo "Done. Your repository and run.conf were not touched."
  exit 0
fi

if [[ "$MODE" == "check" ]]; then
  builder_label="not installed (not needed for release bundle install)"
  if find_builder; then
    builder_label="${BUILDER_CMD[*]}"
  fi
  detect_previous_install
  echo "App:               Xmemlauncher ($APP_ID)"
  echo "Checkout version:  $(checkout_version || true)"
  echo "Installed:         ${PREVIOUS_VERSION:-no}"
  echo "Repository:        $RECORD_REPO"
  echo "Release bundle:    ${RELEASE_BASE_URL}/${BUNDLE_NAME}"
  echo "Flatpak:           $(flatpak --version)"
  echo "Runtime 51:        $(have_ref "$RUNTIME_REF" && echo "installed" || echo "missing (will install from Flathub)")"
  echo "flatpak-builder:   $builder_label"
  echo "SDK 51:            $(have_ref "$SDK_REF" && echo "installed" || echo "not installed (only needed for --from-source)")"
  echo "Existing run.conf: $([[ -f "$RECORD_REPO/run.conf" ]] && echo "present (will be preserved untouched)" || echo "not created yet")"
  exit 0
fi

if [[ "$MODE" == "build-only" ]]; then
  require_builder
  mkdir -p "$CACHE_ROOT"
  BUILDER_ARGS=(
    --force-clean
    --disable-rofiles-fuse
    --default-branch="$APP_BRANCH"
    --state-dir="$STATE_DIR"
  )
  if ! have_ref "$RUNTIME_REF" || ! have_ref "$SDK_REF"; then
    echo "Ensuring Flathub remote and GNOME 51 runtime/SDK are installed…"
    flatpak remote-add --user --if-not-exists flathub "$FLATHUB_REPO"
    BUILDER_ARGS+=(--install-deps-from=flathub)
  fi
  echo "Building Xmemlauncher Flatpak (staging only, not installing)…"
  "${BUILDER_CMD[@]}" "${BUILDER_ARGS[@]}" "$BUILD_DIR" "$MANIFEST"
  echo "Build succeeded cleanly in $BUILD_DIR."
  exit 0
fi

if [[ "$MODE" == "make-bundle" ]]; then
  require_builder
  mkdir -p "$CACHE_ROOT"
  if [[ -z "$BUNDLE_OUT" ]]; then
    BUNDLE_OUT="$CACHE_ROOT/$BUNDLE_NAME"
  fi
  mkdir -p "$(dirname "$BUNDLE_OUT")"
  rm -rf "$EXPORT_REPO"

  BUILDER_ARGS=(
    --force-clean
    --disable-rofiles-fuse
    --default-branch="$APP_BRANCH"
    --repo="$EXPORT_REPO"
    --state-dir="$STATE_DIR"
  )
  if ! have_ref "$RUNTIME_REF" || ! have_ref "$SDK_REF"; then
    echo "Ensuring Flathub remote and GNOME 51 runtime/SDK are installed…"
    flatpak remote-add --user --if-not-exists flathub "$FLATHUB_REPO"
    BUILDER_ARGS+=(--install-deps-from=flathub)
  fi

  echo "Building OSTree export for $APP_ID ($APP_BRANCH)…"
  "${BUILDER_CMD[@]}" "${BUILDER_ARGS[@]}" "$BUILD_DIR" "$MANIFEST"

  echo "Creating single-file Flatpak bundle at $BUNDLE_OUT…"
  flatpak build-bundle \
    --runtime-repo="$FLATHUB_REPO" \
    "$EXPORT_REPO" \
    "$BUNDLE_OUT" \
    "$APP_ID" \
    "$APP_BRANCH"

  if command -v sha256sum >/dev/null 2>&1; then
    (
      cd "$(dirname "$BUNDLE_OUT")"
      sha256sum "$(basename "$BUNDLE_OUT")" > "$(basename "$BUNDLE_OUT").sha256"
    )
    echo "Wrote checksum: ${BUNDLE_OUT}.sha256"
  fi

  ls -lh "$BUNDLE_OUT"
  exit 0
fi

if [[ -f "$RECORD_REPO/run.conf" ]]; then
  echo "Preserving existing run.conf untouched."
fi

detect_previous_install
if [[ -n "$PREVIOUS_VERSION" ]]; then
  echo "Found an installed Xmemlauncher $PREVIOUS_VERSION; it will be updated."
fi

case "$MODE" in
  bundle)
    install_from_bundle "$LOCAL_BUNDLE"
    ;;
  source)
    build_from_source_install
    ;;
  release)
    DOWNLOADED_BUNDLE=""
    CHECKOUT_VER="$(checkout_version)"
    if download_release_bundle; then
      BUNDLE_VER="$(bundle_version "$DOWNLOADED_BUNDLE")"
      if [[ -n "$CHECKOUT_VER" && -n "$BUNDLE_VER" ]] && version_is_older "$BUNDLE_VER" "$CHECKOUT_VER"; then
        echo
        echo "Prebuilt release bundle ($RELEASE_TAG) is $BUNDLE_VER, older than this checkout ($CHECKOUT_VER)."
        if find_builder; then
          echo "Building $CHECKOUT_VER locally from source with ${BUILDER_CMD[*]}…"
          build_from_source_install
        elif [[ -n "$PREVIOUS_VERSION" ]] && ! version_is_older "$PREVIOUS_VERSION" "$BUNDLE_VER"; then
          echo "Refusing to reinstall/downgrade $PREVIOUS_VERSION with older release bundle $BUNDLE_VER." >&2
          echo "Wait a few minutes for the $CHECKOUT_VER release build to publish, or install flatpak-builder and run:" >&2
          echo "  ./install-launcher.sh --from-source" >&2
          exit 1
        else
          echo "Note: installing $BUNDLE_VER for now while the $CHECKOUT_VER release bundle builds; re-run ./install-launcher.sh later to update." >&2
          install_from_bundle "$DOWNLOADED_BUNDLE"
        fi
      else
        install_from_bundle "$DOWNLOADED_BUNDLE"
      fi
    else
      echo
      echo "Could not download prebuilt release bundle from ${RELEASE_BASE_URL}/${BUNDLE_NAME}." >&2
      if find_builder; then
        echo "Falling back to building locally from source with ${BUILDER_CMD[*]}…" >&2
        build_from_source_install
      else
        echo "Check your internet connection, pass a local file with --bundle <file>," >&2
        echo "or install flatpak-builder and run ./install-launcher.sh --from-source." >&2
        exit 1
      fi
    fi
    ;;
esac

finalize_install
