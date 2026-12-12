#!/usr/bin/env bash
# Exercise the real installer without Flatpak, downloads or host configuration.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/repo/launcher/flatpak"
cp "$repo/install-launcher.sh" "$tmp/repo/"
touch "$tmp/repo/run.sh" "$tmp/repo/run.conf.default" "$tmp/bundle.flatpak"
touch "$tmp/repo/launcher/flatpak/io.github.tim_van_oudheusden.Xmemlauncher.json"
printf 'preserve me\n' > "$tmp/repo/run.conf"
export HOME="$tmp/home" XDG_CACHE_HOME="$tmp/cache" XDG_DATA_HOME="$tmp/data"
export PATH="$tmp/bin:$PATH" MOCK_STATE="$tmp/state"
mkdir -p "$HOME"
cat > "$tmp/bin/flatpak" <<'MOCK'
#!/usr/bin/env bash
set -eu
app=io.github.tim_van_oudheusden.Xmemlauncher
case "$1" in
  --version) echo "Flatpak mock" ;;
  info)
    case "$*" in
      "info --user $app//stable")
        [[ -f "$MOCK_STATE" ]] || exit 1
        if [[ "$(cat "$MOCK_STATE")" != unknown ]]; then
          printf '    Version: %s\n' "$(cat "$MOCK_STATE")"
        fi
        ;;
      "info --user org.gnome.Platform/x86_64/51") exit 0 ;;
      *) exit 1 ;;
    esac
    ;;
  install) printf '0.2.1\n' > "$MOCK_STATE" ;;
  *) echo "Unexpected Flatpak operation: $*" >&2; exit 99 ;;
esac
MOCK
chmod +x "$tmp/bin/flatpak"
check() { bash "$tmp/repo/install-launcher.sh" --check; }
check > "$tmp/check-fresh"
grep -q 'Installed: *no$' "$tmp/check-fresh"
test ! -e "$HOME/.config/xmemlauncher/launcher.json"
bash "$tmp/repo/install-launcher.sh" --bundle "$tmp/bundle.flatpak" > "$tmp/install"
grep -q 'installed successfully!' "$tmp/install"
python3 - "$HOME/.config/xmemlauncher/launcher.json" "$tmp/repo" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    assert json.load(f)["repo_path"] == sys.argv[2]
PY
printf '0.2.0\n' > "$MOCK_STATE"
check > "$tmp/check-existing"
grep -q 'Installed: *0.2.0$' "$tmp/check-existing"
bash "$tmp/repo/install-launcher.sh" --bundle "$tmp/bundle.flatpak" > "$tmp/update"
grep -q 'updated from 0.2.0 to 0.2.1' "$tmp/update"
printf 'unknown\n' > "$MOCK_STATE"
check > "$tmp/check-unknown"
grep -q 'Installed: *(unknown version)$' "$tmp/check-unknown"
printf 'preserve me\n' | cmp - "$tmp/repo/run.conf"
echo "PASS: first install, check, upgrade, missing version and preserved run.conf"
