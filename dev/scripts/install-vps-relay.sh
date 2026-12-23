#!/usr/bin/env bash
# Установка пользовательского сервиса без открытия сетевых портов.
set -euo pipefail
umask 077
base="$HOME/.local/share/prism-relay"
units="$HOME/.config/systemd/user"
envfile="$HOME/.config/prism-relay.env"
node_path="$(command -v node)"
node -e 'if(Number(process.versions.node.split(".")[0])<20)throw Error("Требуется Node 20+")'
mkdir -p "$base" "$units"
if [[ ! -e "$envfile" ]]; then
  node -e 'const c=require("node:crypto");for(const k of ["PRISM_RELAY_SECRET","PRISM_PC_SECRET"])console.log(k+"="+c.randomBytes(32).toString("hex"))' > "$envfile"
fi
chmod 600 "$envfile"
install -m 600 "$(dirname "$0")/cloud-relay.mjs" "$base/cloud-relay.mjs"
cat > "$units/prism-relay.service" <<EOF
[Unit]
Description=Prism relay
After=network.target
[Service]
EnvironmentFile=%h/.config/prism-relay.env
ExecStart="$node_path" "%h/.local/share/prism-relay/cloud-relay.mjs"
Restart=on-failure
RestartSec=5
NoNewPrivileges=yes
UMask=0077
[Install]
WantedBy=default.target
EOF
systemctl --user daemon-reload
systemctl --user enable prism-relay
systemctl --user restart prism-relay
systemctl --user is-active prism-relay
echo "Настройки в $envfile. Подключите HTTPS-прокси к 127.0.0.1:43920."
