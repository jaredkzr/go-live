#!/bin/sh
# One-time setup, run with sudo from the repository:  sudo deploy/install.sh
# Installs the systemd unit, opens the port to the LAN, and puts the dashboard
# on https://<this machine>.<tailnet>.ts.net through tailscale serve.
set -eu
cd "$(dirname "$0")"
PORT=8787
LAN=192.168.0.0/24
OWNER=${SUDO_USER:-jared}

if [ ! -x "/home/$OWNER/.cargo/bin/golive-server" ]; then
  echo "Install the binary first (as $OWNER): cargo install --path ." >&2
  exit 1
fi
# The unit's ReadWritePaths must exist before it starts.
sudo -u "$OWNER" mkdir -p "/home/$OWNER/.local/share/golive-server" "/home/$OWNER/.config/golive-server"

install -m 644 golive-server.service /etc/systemd/system/golive-server.service
systemctl daemon-reload
systemctl enable --now golive-server
systemctl restart golive-server

if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  ufw allow from "$LAN" to any port "$PORT" proto tcp comment "golive-server LAN"
  ufw allow in on tailscale0 to any port "$PORT" proto tcp comment "golive-server tailnet"
fi

# Needs HTTPS certificates enabled for the tailnet (admin console → DNS).
if ! tailscale serve --bg --https=443 "http://127.0.0.1:$PORT"; then
  echo "tailscale serve failed: enable HTTPS certificates at https://login.tailscale.com/admin/dns and run this again." >&2
fi

systemctl --no-pager status golive-server | head -5
tailscale serve status || true
