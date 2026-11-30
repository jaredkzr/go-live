#!/bin/sh
# Desktop setup, run as yourself (no sudo):  deploy/install-desktop.sh
# Puts the readings in the GNOME top bar at login (golive-server tray), adds a
# Go Live launcher that opens the dashboard, and retires Go Live desktop's
# own top bar and launcher, which the server replaces. Run it again after
# moving the binary; it changes nothing that is already in place.
set -eu
BIN="$HOME/.cargo/bin/golive-server"
APPS="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
AUTOSTART="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
OLD=sh.kizer.golive-desktop.desktop
NEW=sh.kizer.golive-server.desktop
TRAY=sh.kizer.golive-server-tray.desktop

if [ ! -x "$BIN" ]; then
  echo "Install the binary first: cargo install --path ." >&2
  exit 1
fi
mkdir -p "$APPS" "$AUTOSTART"

cat > "$APPS/$NEW" <<EOF
[Desktop Entry]
Type=Application
Name=Go Live
Comment=Air quality dashboard for the AirGradient Go
Exec="$BIN" open
Icon=weather-overcast
Categories=Utility;
EOF

cat > "$AUTOSTART/$TRAY" <<EOF
[Desktop Entry]
Type=Application
Name=Go Live top bar
Comment=The AirGradient Go's readings in the top bar
Exec="$BIN" tray
Icon=weather-overcast
NoDisplay=true
X-GNOME-Autostart-enabled=true
EOF

# Retire Go Live desktop, if it's still here: its top bar, its login item and
# its launcher.
pkill -x golive 2>/dev/null || true
rm -f "$AUTOSTART/$OLD" "$APPS/$OLD"

# Keep the dock's pin where it was, now on the new launcher.
if command -v gsettings >/dev/null; then
  favs=$(gsettings get org.gnome.shell favorite-apps)
  case "$favs" in
    *"'$NEW'"*) ;;
    *"'$OLD'"*) gsettings set org.gnome.shell favorite-apps "$(echo "$favs" | sed "s/'$OLD'/'$NEW'/")" ;;
  esac
fi
update-desktop-database "$APPS" 2>/dev/null || true

# Start the top bar now; it exits at once if it's already running.
gio launch "$AUTOSTART/$TRAY" 2>/dev/null || setsid -f "$BIN" tray >/dev/null 2>&1
echo "Installed $APPS/$NEW and $AUTOSTART/$TRAY"
