#!/usr/bin/env bash
# Opens the window and the QuickLook panel in a KWin without a screen, and checks that both draw their first frame.
# It does not touch the desktop, the settings or the session bus of whoever runs it.
# Usage: scripts/gui-smoke.sh [path of marktiny-gui]
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
gui=$(realpath "${1:-$root/target/debug/marktiny-gui}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/home" "$work/run"

cat > "$work/session.sh" <<SESSION
for mode in "" --quicklook; do
  timeout 20 "$gui" \$mode --bench-first-frame "$root/tests/fixtures/comprehensive_gfm.md"
  echo "exit=\$? mode=\${mode:-window}"
done > "$work/out.txt" 2>&1
SESSION

# KWIN_COMPOSE=Q: draw without a graphics card.
timeout 60 env -u DISPLAY -u WAYLAND_DISPLAY KWIN_COMPOSE=Q \
  HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" XDG_RUNTIME_DIR="$work/run" \
  dbus-run-session -- kwin_wayland --virtual --width 1280 --height 900 --no-lockscreen \
  --exit-with-session "bash '$work/session.sh'" > "$work/kwin.log" 2>&1 || true

cat "$work/out.txt" || true
if ! grep -q '^BENCH_FIRST_FRAME_MS=.* MODE=window$' "$work/out.txt" ||
  ! grep -q '^BENCH_FIRST_FRAME_MS=.* MODE=quicklook$' "$work/out.txt" ||
  [ "$(grep -c '^exit=0 ' "$work/out.txt")" != 2 ]; then
  echo "The window or the panel did not draw. Log of KWin:" >&2
  tail -n 40 "$work/kwin.log" >&2
  exit 1
fi
