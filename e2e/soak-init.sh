#!/bin/bash
# Sets up the machine that e2e/soak.py looks after: Docker, a PostgreSQL that is always used a little, and a web server.
set -euo pipefail
mkdir -p ~/soak
sudo apt-get update -q
sudo DEBIAN_FRONTEND=noninteractive apt-get install -yq docker.io
sudo docker rm -f pg 2>/dev/null || true
sudo docker run -d --name pg --restart always -e POSTGRES_PASSWORD=soak -p 127.0.0.1:15432:5432 -v pg:/var/lib/postgresql postgres:19
until sudo docker exec pg pg_isready -h 127.0.0.1 -U postgres; do sleep 1; done
sudo docker exec pg pgbench -U postgres -i -q -s 10 postgres
sudo tee /etc/systemd/system/soak-web.service >/dev/null <<'UNIT'
[Service]
User=dev
WorkingDirectory=/home/dev/soak
ExecStart=/usr/bin/python3 -m http.server 18080
Restart=always
[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl enable --now soak-web
