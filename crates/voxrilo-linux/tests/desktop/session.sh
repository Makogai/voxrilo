#!/bin/sh
# Runs a command in a desktop session of its own: an invisible screen, a window
# manager with transparency, a panel with a tray, and a message bus.
# DPI=192 makes everything twice as large.
set -eu
if [ -z "${VOXRILO_SESSION:-}" ]; then
    home=$(mktemp -d)
    mkdir -m 700 "$home/run"
    status=0
    env -u WAYLAND_DISPLAY VOXRILO_SESSION=1 HOME="$home" XDG_RUNTIME_DIR="$home/run" \
        XDG_DATA_HOME="$home/data" XDG_CONFIG_HOME="$home/config" XDG_CURRENT_DESKTOP=XFCE \
        XDG_SESSION_TYPE=x11 DISPLAY="${SCREEN:-:77}" \
        dbus-run-session -- "$0" "$@" || status=$?
    # Services of the session may still be writing.
    rm -rf "$home" 2>/dev/null || true
    exit "$status"
fi
Xvfb "$DISPLAY" -screen 0 "${SIZE:-1440x900}x24" -dpi "${DPI:-96}" -nolisten tcp -noreset >/dev/null 2>&1 &
screen=$!
trap 'kill "$screen" 2>/dev/null || true' EXIT
for _ in $(seq 100); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.05; done
echo "Xft.dpi: ${DPI:-96}" | xrdb -merge
hsetroot -solid "${BACKGROUND:-#6d8299}" >/dev/null
xfconf-query -c xfwm4 -p /general/use_compositing -n -t bool -s "${COMPOSITING:-true}" || true
xfwm4 >/dev/null 2>&1 &
if [ -n "${PANEL:-}" ]; then
    xfconf-query -c xfce4-panel -p /panels -n -a -t int -s 1
    xfconf-query -c xfce4-panel -p /panels/panel-1/position -n -t string -s "p=6;x=0;y=0"
    xfconf-query -c xfce4-panel -p /panels/panel-1/length -n -t uint -s 100
    xfconf-query -c xfce4-panel -p /panels/panel-1/position-locked -n -t bool -s true
    xfconf-query -c xfce4-panel -p /panels/panel-1/plugin-ids -n -a -t int -s 1 -t int -s 2 -t int -s 3
    xfconf-query -c xfce4-panel -p /plugins/plugin-1 -n -t string -s separator
    xfconf-query -c xfce4-panel -p /plugins/plugin-1/expand -n -t bool -s true
    xfconf-query -c xfce4-panel -p /plugins/plugin-2 -n -t string -s systray
    xfconf-query -c xfce4-panel -p /plugins/plugin-3 -n -t string -s clock
    xfce4-panel --disable-wm-check >/dev/null 2>&1 &
fi
for _ in $(seq 100); do xprop -root _NET_SUPPORTING_WM_CHECK | grep -q '#' && break; sleep 0.05; done
sleep 0.5
"$@"
