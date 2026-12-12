#!/usr/bin/env bash
# One-line install of VIctory xmem and Xmemlauncher:
#
#   curl -fsSL https://raw.githubusercontent.com/lobomfz/VIctory-xmem/main/install.sh | bash
#
# Downloads (git clone) the repository into a folder named VIctory-xmem inside the folder you run
# it from, after asking you to confirm that folder, then installs or updates Xmemlauncher with
# ./install-launcher.sh. Run again in the same place to update: an existing checkout is pulled
# (fast-forward only) instead of cloned.
#
# Options (after `bash -s --` when piped from curl):
#   --dir <path>     Put the checkout at <path> instead of ./VIctory-xmem (no question asked)
#   --yes            Do not ask; use ./VIctory-xmem in the current folder
#   --no-launcher    Only download the repository, do not install Xmemlauncher
#   -h, --help       Show this help
#
# Environment: XMEM_DIR (same as --dir), XMEM_REPO_URL (another git URL), XMEM_BRANCH,
# XMEM_ALLOW_ROOT=1 (run as root, e.g. inside a container).
set -euo pipefail

REPO_URL="${XMEM_REPO_URL:-https://github.com/lobomfz/VIctory-xmem.git}"
BRANCH="${XMEM_BRANCH:-main}"
FOLDER_NAME="VIctory-xmem"
TARGET="${XMEM_DIR:-}"
ASSUME_YES=0
INSTALL_LAUNCHER=1

if [[ -t 1 ]]; then
  BOLD=$'\e[1m'; RED=$'\e[1;31m'; YELLOW=$'\e[1;33m'; GREEN=$'\e[1;32m'; RESET=$'\e[0m'
else
  BOLD=""; RED=""; YELLOW=""; GREEN=""; RESET=""
fi

die() { echo "${RED}error:${RESET} $*" >&2; exit 1; }

while (($# > 0)); do
  case "$1" in
    --dir) shift; (($# > 0)) || die "--dir needs a path"; TARGET="$1" ;;
    --yes|-y) ASSUME_YES=1 ;;
    --no-launcher) INSTALL_LAUNCHER=0 ;;
    -h|--help)
      # Works from a file; when piped, print the same text by hand.
      if [[ -f "${BASH_SOURCE[0]:-}" ]]; then sed -n '2,20s/^# \{0,1\}//p' "${BASH_SOURCE[0]}"
      else echo "Usage: curl -fsSL <url>/install.sh | bash -s -- [--dir <path>] [--yes] [--no-launcher]"; fi
      exit 0 ;;
    *) die "unknown option: $1 (try --help)" ;;
  esac
  shift
done

(( EUID != 0 )) || [[ "${XMEM_ALLOW_ROOT:-0}" == 1 ]] || die "run this as your normal user, not with sudo."
command -v git >/dev/null 2>&1 || die "git is not installed. Install it with your package manager (for example: sudo dnf install git, sudo apt install git, sudo pacman -S git) and run this again."

# Questions are read from the terminal, because with `curl … | bash` stdin is the script itself.
TTY=""
if [[ -r /dev/tty ]] && { : < /dev/tty; } 2>/dev/null; then TTY=/dev/tty; fi
ask() {  # ask <prompt> <default>; prints the answer
  local answer=""
  if [[ -z "$TTY" ]]; then echo "$2"; return; fi
  read -r -p "$1" answer < "$TTY" || true
  echo "${answer:-$2}"
}

here="$(pwd -P)"
home_dir="$(cd "$HOME" 2>/dev/null && pwd -P || echo "$HOME")"

if [[ -z "$TARGET" ]]; then
  TARGET="$here/$FOLDER_NAME"
  if (( ! ASSUME_YES )); then
    [[ -n "$TTY" ]] || die "no terminal to ask in. Pass --yes to install into $TARGET, or --dir <path>."
    echo
    echo "${BOLD}VIctory xmem installer${RESET}"
    echo "This downloads VIctory xmem (with git) and installs Xmemlauncher."
    echo "Builds, caches and saves live in the same folder: plan on about 20 GB free."
    echo
    if [[ "$here" == "$home_dir" ]]; then
      echo "${YELLOW}┌──────────────────────────────────────────────────────────────────────┐${RESET}"
      echo "${YELLOW}│  WARNING: you are in your HOME folder ($HOME)${RESET}"
      echo "${YELLOW}│                                                                      │${RESET}"
      echo "${YELLOW}│  Most people keep VIctory xmem in a subfolder, such as ~/Games.      │${RESET}"
      echo "${YELLOW}│  Answer n below to type another folder, or press Ctrl+C, then        │${RESET}"
      echo "${YELLOW}│  cd into the folder you want and run the command again.              │${RESET}"
      echo "${YELLOW}└──────────────────────────────────────────────────────────────────────┘${RESET}"
      echo
    fi
    echo "It will be put in:  ${BOLD}$TARGET${RESET}"
    reply="$(ask "Install it in the folder you ran this from ($here)? [y/N] " "n")"
    if [[ ! "$reply" =~ ^[Yy]([Ee][Ss])?$ ]]; then
      parent="$(ask "Folder to install into instead (VIctory-xmem is created inside it), empty to cancel: " "")"
      [[ -n "$parent" ]] || { echo "Cancelled. Nothing was changed."; exit 0; }
      parent="${parent/#\~/$HOME}"
      mkdir -p "$parent"
      TARGET="$(cd "$parent" && pwd -P)/$FOLDER_NAME"
      if [[ "$(dirname "$TARGET")" == "$home_dir" ]]; then
        reply="$(ask "${YELLOW}That is your home folder again.${RESET} Continue with $TARGET? [y/N] " "n")"
        [[ "$reply" =~ ^[Yy] ]] || { echo "Cancelled. Nothing was changed."; exit 0; }
      fi
    fi
  fi
fi
TARGET="${TARGET/#\~/$HOME}"
# Resolve symlinks and missing path components before checking the parents.
resolved_target="$(realpath -m -- "$TARGET")" || die "cannot resolve $TARGET"
ancestor="$(dirname -- "$resolved_target")"
while :; do
  if [[ -f "$ancestor/.victory-root" ]]; then
    die "installation is inside another VIctory checkout ($ancestor). Choose a folder beside it, not inside it."
  fi
  [[ "$ancestor" != / ]] || break
  ancestor="$(dirname -- "$ancestor")"
done

if [[ -d "$TARGET/.git" ]]; then
  echo "Found a checkout at $TARGET; updating it (git pull --ff-only)…"
  if [[ -n "$(git -C "$TARGET" status --porcelain --untracked-files=no)" ]]; then
    echo "${YELLOW}It has local changes, so it is left as it is.${RESET}"
  else
    git -C "$TARGET" pull --ff-only || echo "${YELLOW}Could not fast-forward; the checkout was left as it is.${RESET}"
  fi
elif [[ -e "$TARGET" ]] && [[ -n "$(ls -A "$TARGET" 2>/dev/null)" ]]; then
  die "$TARGET exists and is not an empty folder. Pick another place with --dir <path>."
else
  echo "Downloading VIctory xmem into $TARGET…"
  git clone --branch "$BRANCH" "$REPO_URL" "$TARGET"
fi

if (( INSTALL_LAUNCHER )); then
  if command -v flatpak >/dev/null 2>&1; then
    echo
    "$TARGET/install-launcher.sh" --repo "$TARGET"
  else
    echo
    echo "${YELLOW}flatpak is not installed, so Xmemlauncher was not installed.${RESET}"
    echo "Install flatpak, then run: $TARGET/install-launcher.sh"
  fi
fi

echo
echo "${GREEN}Done.${RESET} VIctory xmem is in ${BOLD}$TARGET${RESET}"
if (( INSTALL_LAUNCHER )) && command -v flatpak >/dev/null 2>&1; then
  echo "Open ${BOLD}Xmemlauncher${RESET} from your app menu: it shows what is still missing and runs every step for you."
else
  echo "Next: cd \"$TARGET\" and follow the README (./setup.sh, then ./run.sh play)."
fi
