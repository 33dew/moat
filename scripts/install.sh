#!/bin/sh
set -eu

REPO=${MOAT_REPO:-33dew/moat}
VERSION=${MOAT_VERSION:-latest}
PREFIX=${MOAT_PREFIX:-/usr/local/bin}
UNIT=/etc/systemd/system/moat.service

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
die() { printf '\033[31merror:\033[0m %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

[ "$(uname -s)" = Linux ] || die "Moat runs on Linux only"
[ "$(id -u)" = 0 ] || die "run as root (sudo sh install.sh)"
case "$(uname -m)" in
    x86_64 | amd64) ARCH=x86_64 ;;
    aarch64 | arm64) ARCH=aarch64 ;;
    *) die "unsupported architecture $(uname -m); build from source" ;;
esac

SOCK=${DOCKER_HOST:-unix:///var/run/docker.sock}
[ -S "${SOCK#unix://}" ] || die "Docker Engine is required and must be running: https://docs.docker.com/engine/install/"

missing=""
have mkfs.ext4 || missing="$missing e2fsprogs"
have iptables || missing="$missing iptables"
have tc || missing="$missing iproute2"
if [ -n "$missing" ]; then
    say "installing$missing"
    if have apt-get; then
        apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $missing >/dev/null
    elif have dnf; then
        dnf install -y -q $(echo "$missing" | sed 's/iproute2/iproute/') >/dev/null
    elif have yum; then
        yum install -y -q $(echo "$missing" | sed 's/iproute2/iproute/') >/dev/null
    elif have apk; then
        apk add -q $missing
    elif have pacman; then
        pacman -Sy --noconfirm --needed $(echo "$missing" | sed 's/iproute2/iproute2/') >/dev/null
    else
        die "install$missing with your package manager and run this again"
    fi
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

if [ -n "${MOAT_BINARY:-}" ]; then
    say "using local binary $MOAT_BINARY"
    cp "$MOAT_BINARY" "$TMP/moat"
else
    have curl || die "curl is required"
    if [ "$VERSION" = latest ]; then
        BASE="https://github.com/$REPO/releases/latest/download"
    else
        BASE="https://github.com/$REPO/releases/download/v${VERSION#v}"
    fi
    say "downloading moat-$ARCH-linux ($VERSION)"
    curl -fsSL -o "$TMP/moat" "$BASE/moat-$ARCH-linux" || die "download failed: $BASE/moat-$ARCH-linux"
    curl -fsSL -o "$TMP/SHA256SUMS" "$BASE/SHA256SUMS" || die "download failed: $BASE/SHA256SUMS"
    want=$(awk -v f="moat-$ARCH-linux" '$2 == f || $2 == "*"f {print $1}' "$TMP/SHA256SUMS")
    got=$(sha256sum "$TMP/moat" | awk '{print $1}')
    [ -n "$want" ] && [ "$want" = "$got" ] || die "checksum mismatch for moat-$ARCH-linux"
    say "checksum ok"
fi
upgrade=false
[ -x "$PREFIX/moat" ] && upgrade=true
install -m 755 "$TMP/moat" "$PREFIX/moat.new"
"$PREFIX/moat.new" --version >/dev/null 2>&1 || { rm -f "$PREFIX/moat.new"; die "the binary does not run on this machine"; }
mv -f "$PREFIX/moat.new" "$PREFIX/moat"
say "installed $("$PREFIX/moat" --version) to $PREFIX/moat"

if ! "$PREFIX/moat" check; then
    printf '\n'
    die "this host is missing something Moat needs (see above); fix it and run this script again"
fi

if [ -n "${MOAT_API_DOMAIN:-}" ]; then
    "$PREFIX/moat" config api_domain "$MOAT_API_DOMAIN" >/dev/null 2>&1 || die "invalid MOAT_API_DOMAIN $MOAT_API_DOMAIN"
    "$PREFIX/moat" config listen 127.0.0.1:8080 >/dev/null 2>&1
    say "api will be served at https://$MOAT_API_DOMAIN (point its DNS here; ports 80 and 443 must be open)"
fi

if have systemctl && [ -d /run/systemd/system ]; then
    cat > "$UNIT" <<EOF
[Unit]
Description=Moat node daemon
Documentation=https://github.com/$REPO
After=docker.service network-online.target
Wants=network-online.target
Requires=docker.service

[Service]
Type=simple
ExecStart=$PREFIX/moat daemon
Restart=always
RestartSec=2
KillMode=mixed
TimeoutStopSec=30
LimitNOFILE=1048576
LimitCORE=0
TasksMax=infinity
OOMScoreAdjust=-900
UMask=0077

[Install]
WantedBy=multi-user.target
EOF
    systemctl daemon-reload
    if $upgrade && systemctl is-active -q moat; then
        systemctl restart moat
        say "moat upgraded and restarted; running servers were not touched"
    else
        systemctl enable --now moat >/dev/null 2>&1
        say "moat is running (systemctl status moat, journalctl -u moat -f)"
    fi
    sleep 2
else
    say "no systemd found: start the daemon with \`$PREFIX/moat daemon\` under your init system"
fi

API_DOMAIN=$("$PREFIX/moat" config api_domain | tr -d '"')
printf '\nNode token for your panel (keep it secret):\n  %s\n\n' "$("$PREFIX/moat" token)"
if [ "$API_DOMAIN" != null ] && [ -n "$API_DOMAIN" ]; then
    printf 'API:   https://%s\n' "$API_DOMAIN"
else
    printf 'API:   http://%s:8080 (plain HTTP)\n' "$(hostname -f 2>/dev/null || hostname)"
fi
printf 'SFTP:  port 2022\nSites: ports 80 and 443\nSpec:  https://github.com/%s/blob/main/docs/openapi.yaml\n' "$REPO"
if [ "$API_DOMAIN" = null ] || [ -z "$API_DOMAIN" ]; then
    cat <<EOF

The API is plain HTTP. Before your panel talks to it over the internet, give it a domain
(Let's Encrypt certificate, served on 443 by the built-in proxy) and close port 8080:
  moat config api_domain node1.example.com
  moat config listen 127.0.0.1:8080
  systemctl restart moat
EOF
fi
