#!/bin/bash
# =====================================================================
#  VozLimpia Llamadas (B1) - Instalador para VPS con WHM/cPanel
#  Instala: servidor de señalización (Node, systemd), proxy Apache con
#  WebSocket, coturn (TURN) con credenciales temporales y firewall.
#  Uso:  bash instalar.sh llamadas.tudominio.com
#  Re-ejecutarlo ACTUALIZA la app conservando el secreto TURN.
# =====================================================================
set -euo pipefail

R='\033[31m'; G='\033[32m'; Y='\033[33m'; C='\033[36m'; N='\033[0m'
paso() { echo -e "\n${C}==> $*${N}"; }
ok()   { echo -e "${G}  ✔ $*${N}"; }
warn() { echo -e "${Y}  ! $*${N}"; }
die()  { echo -e "${R}  ✘ $*${N}"; exit 1; }

DOMAIN="${1:-}"
[[ -z "$DOMAIN" ]] && read -rp "Subdominio para las llamadas (ej. llamadas.tudominio.com): " DOMAIN
DOMAIN="${DOMAIN,,}"
[[ $EUID -eq 0 ]] || die "Ejecuta como root."
[[ "$DOMAIN" =~ ^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$ ]] || die "Dominio inválido: $DOMAIN"

SRC="$(cd "$(dirname "$0")" && pwd)"
APP=/opt/vozlimpia-llamadas
ETC=/etc/vozlimpia
SVC=vozlimpia-llamadas
PORT=8090
RUSER=vozlimpia

# ---------------------------------------------------------------
paso "1/9 Comprobaciones"
[[ -x /usr/local/cpanel/cpanel ]] || die "No se detectó cPanel/WHM en este servidor."
[[ -f "$SRC/server/server.js" ]] || die "Falta la carpeta server/ junto a este script."
CPUSER="$(/scripts/whoowns "$DOMAIN" 2>/dev/null || true)"
[[ -z "$CPUSER" ]] && CPUSER="$(awk -F': ' -v d="$DOMAIN" '$1==d{print $2}' /etc/userdomains 2>/dev/null || true)"
[[ -n "$CPUSER" ]] || die "El dominio $DOMAIN no existe en cPanel. Créalo primero como subdominio (con su DNS) y espera a que AutoSSL emita el certificado."
ok "Dominio $DOMAIN pertenece al usuario cPanel: $CPUSER"
PUBIP="$(curl -s4 --max-time 8 https://api.ipify.org || true)"
[[ "$PUBIP" =~ ^[0-9.]+$ ]] || PUBIP="$(hostname -I | awk '{print $1}')"
ok "IP pública: $PUBIP"
DNSIP="$(getent ahostsv4 "$DOMAIN" | awk 'NR==1{print $1}' || true)"
if [[ "$DNSIP" != "$PUBIP" ]]; then warn "El DNS de $DOMAIN apunta a '${DNSIP:-nada}' y no a $PUBIP. Corrígelo o las llamadas no funcionarán."; else ok "DNS correcto"; fi
CERTDIR="/var/cpanel/ssl/apache_tls/$DOMAIN"
if [[ -f "$CERTDIR/combined" ]]; then ok "Certificado SSL encontrado (AutoSSL)"; else warn "Aún no hay certificado SSL para $DOMAIN. Ejecuta AutoSSL en WHM; TURN por TLS (5349) quedará inactivo hasta entonces."; fi

# ---------------------------------------------------------------
paso "2/9 Node.js"
NODE=""
for n in /opt/cpanel/ea-nodejs22/bin/node /opt/cpanel/ea-nodejs20/bin/node; do [[ -x $n ]] && NODE=$n && break; done
if [[ -z "$NODE" ]]; then
  dnf -y -q install ea-nodejs20 >/dev/null 2>&1 || yum -y -q install ea-nodejs20 >/dev/null 2>&1 || true
  [[ -x /opt/cpanel/ea-nodejs20/bin/node ]] && NODE=/opt/cpanel/ea-nodejs20/bin/node
fi
[[ -z "$NODE" ]] && command -v node >/dev/null && NODE="$(command -v node)"
[[ -n "$NODE" ]] || die "No se pudo instalar Node.js (ea-nodejs20)."
ok "Node $($NODE -v) en $NODE"

# ---------------------------------------------------------------
paso "3/9 Usuario de servicio y aplicación"
id "$RUSER" >/dev/null 2>&1 || useradd --system --no-create-home --shell /sbin/nologin "$RUSER"
mkdir -p "$APP"
rm -rf "$APP.new" && cp -a "$SRC/server" "$APP.new" && rm -rf "$APP.new/node_modules"
NPM="$(dirname "$NODE")/npm"; [[ -x "$NPM" ]] || NPM="$(command -v npm || true)"
[[ -n "$NPM" ]] || die "No se encontró npm."
( cd "$APP.new" && PATH="$(dirname "$NODE"):$PATH" "$NPM" ci --omit=dev --no-audit --no-fund --loglevel=error ) || die "Fallo instalando dependencias (npm ci)."
rm -rf "$APP.old"; [[ -d "$APP" ]] && mv "$APP" "$APP.old"; mv "$APP.new" "$APP"
chown -R root:"$RUSER" "$APP"; chmod -R u=rwX,g=rX,o= "$APP"
ok "Aplicación en $APP (solo lectura para el servicio)"

# ---------------------------------------------------------------
paso "4/9 Secreto TURN"
mkdir -p "$ETC"
if [[ -f "$ETC/env" ]] && grep -q '^TURN_SECRET=' "$ETC/env"; then
  SECRET="$(grep '^TURN_SECRET=' "$ETC/env" | cut -d= -f2)"; ok "Se conserva el secreto existente"
else
  SECRET="$(openssl rand -hex 32)"; ok "Secreto nuevo generado"
fi
umask 027
cat > "$ETC/env" <<EOF
PORT=$PORT
HOST=127.0.0.1
DOMAIN=$DOMAIN
TURN_HOST=$DOMAIN
TURN_SECRET=$SECRET
EOF
chown root:"$RUSER" "$ETC/env"; chmod 640 "$ETC/env"
umask 022

# ---------------------------------------------------------------
paso "5/9 Servicio systemd"
cat > /etc/systemd/system/$SVC.service <<EOF
[Unit]
Description=VozLimpia Llamadas (señalización WebRTC)
After=network-online.target
Wants=network-online.target

[Service]
User=$RUSER
Group=$RUSER
EnvironmentFile=$ETC/env
WorkingDirectory=$APP
ExecStart=$NODE $APP/server.js
Restart=always
RestartSec=3
# Endurecimiento
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryMax=256M
TasksMax=64

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable "$SVC" >/dev/null 2>&1
systemctl restart "$SVC"
sleep 2
curl -fs "http://127.0.0.1:$PORT/api/health" >/dev/null && ok "Servicio activo en 127.0.0.1:$PORT" || { journalctl -u "$SVC" -n 20 --no-pager; die "El servicio no arrancó."; }
rm -rf "$APP.old"

# ---------------------------------------------------------------
paso "6/9 Apache (proxy HTTPS + WebSocket)"
dnf -y -q install ea-apache24-mod_proxy_wstunnel >/dev/null 2>&1 || yum -y -q install ea-apache24-mod_proxy_wstunnel >/dev/null 2>&1 || warn "No se pudo instalar mod_proxy_wstunnel (se intentará con mod_proxy_http)"
SSLINC="/etc/apache2/conf.d/userdata/ssl/2_4/$CPUSER/$DOMAIN"
STDINC="/etc/apache2/conf.d/userdata/std/2_4/$CPUSER/$DOMAIN"
mkdir -p "$SSLINC" "$STDINC"
cat > "$SSLINC/vozlimpia.conf" <<EOF
# VozLimpia Llamadas - generado por instalar.sh
<IfModule mod_proxy.c>
  ProxyPreserveHost On
  ProxyPass /.well-known !
  ProxyPass /ws ws://127.0.0.1:$PORT/ws
  ProxyPassReverse /ws ws://127.0.0.1:$PORT/ws
  ProxyPass / http://127.0.0.1:$PORT/
  ProxyPassReverse / http://127.0.0.1:$PORT/
</IfModule>
Header always set Strict-Transport-Security "max-age=31536000"
EOF
cat > "$STDINC/vozlimpia.conf" <<EOF
# VozLimpia Llamadas - forzar HTTPS (excepto validación de AutoSSL)
RewriteEngine On
RewriteCond %{REQUEST_URI} !^/\.well-known/
RewriteRule ^ https://$DOMAIN%{REQUEST_URI} [R=301,L]
EOF
/scripts/ensure_vhost_includes --user="$CPUSER" >/dev/null 2>&1 || true
/scripts/rebuildhttpdconf >/dev/null 2>&1
if ! /usr/sbin/apachectl -t >/dev/null 2>&1 && ! httpd -t >/dev/null 2>&1; then
  rm -f "$SSLINC/vozlimpia.conf" "$STDINC/vozlimpia.conf"; /scripts/rebuildhttpdconf >/dev/null 2>&1
  die "La configuración de Apache no es válida; se revirtió. Revisa: httpd -t"
fi
/scripts/restartsrv_httpd >/dev/null 2>&1
ok "Apache configurado para https://$DOMAIN"

# ---------------------------------------------------------------
paso "7/9 coturn (TURN)"
if ! rpm -q coturn >/dev/null 2>&1; then
  rpm -q epel-release >/dev/null 2>&1 || dnf -y -q install epel-release >/dev/null 2>&1 || true
  dnf -y -q install coturn >/dev/null 2>&1 || yum -y -q install coturn >/dev/null 2>&1 || die "No se pudo instalar coturn (EPEL)."
fi
mkdir -p /etc/coturn/certs /var/log/coturn
chown coturn:coturn /var/log/coturn 2>/dev/null || true

# Copia del certificado de AutoSSL para coturn (se refresca a diario)
cat > /usr/local/sbin/vozlimpia-turn-cert <<EOF
#!/bin/bash
# Copia el certificado AutoSSL de $DOMAIN para coturn y reinicia si cambió
SRC="/var/cpanel/ssl/apache_tls/$DOMAIN/combined"
[[ -f "\$SRC" ]] || exit 0
T=\$(mktemp -d)
awk '/BEGIN .*PRIVATE KEY/,/END .*PRIVATE KEY/' "\$SRC" > "\$T/key.pem"
awk '/BEGIN CERTIFICATE/,/END CERTIFICATE/' "\$SRC" > "\$T/cert.pem"
if ! cmp -s "\$T/cert.pem" /etc/coturn/certs/cert.pem 2>/dev/null; then
  install -o coturn -g coturn -m 600 "\$T/key.pem" /etc/coturn/certs/key.pem
  install -o coturn -g coturn -m 644 "\$T/cert.pem" /etc/coturn/certs/cert.pem
  systemctl is-active --quiet coturn && systemctl restart coturn
fi
rm -rf "\$T"
EOF
chmod 700 /usr/local/sbin/vozlimpia-turn-cert
/usr/local/sbin/vozlimpia-turn-cert
echo "17 4 * * * root /usr/local/sbin/vozlimpia-turn-cert" > /etc/cron.d/vozlimpia-turn-cert

if [[ -f /etc/coturn/turnserver.conf && ! -f /etc/coturn/turnserver.conf.orig ]]; then cp /etc/coturn/turnserver.conf /etc/coturn/turnserver.conf.orig; fi
TLSCONF="# TLS inactivo: falta certificado"
[[ -s /etc/coturn/certs/cert.pem ]] && TLSCONF="tls-listening-port=5349
cert=/etc/coturn/certs/cert.pem
pkey=/etc/coturn/certs/key.pem
no-tlsv1
no-tlsv1_1"
umask 077
cat > /etc/coturn/turnserver.conf <<EOF
# VozLimpia - generado por instalar.sh
listening-port=3478
$TLSCONF
external-ip=$PUBIP
realm=$DOMAIN
server-name=$DOMAIN
use-auth-secret
static-auth-secret=$SECRET
fingerprint
min-port=49160
max-port=49200
# Límites anti-abuso (solo audio)
total-quota=200
user-quota=4
max-bps=192000
stale-nonce=600
no-multicast-peers
no-cli
no-stdout-log
log-file=/var/log/coturn/turn.log
simple-log
# Seguridad: bloquear acceso a redes internas y al propio servidor (anti-SSRF)
denied-peer-ip=0.0.0.0-0.255.255.255
denied-peer-ip=10.0.0.0-10.255.255.255
denied-peer-ip=100.64.0.0-100.127.255.255
denied-peer-ip=127.0.0.0-127.255.255.255
denied-peer-ip=169.254.0.0-169.254.255.255
denied-peer-ip=172.16.0.0-172.31.255.255
denied-peer-ip=192.0.0.0-192.0.0.255
denied-peer-ip=192.168.0.0-192.168.255.255
denied-peer-ip=198.18.0.0-198.19.255.255
denied-peer-ip=224.0.0.0-255.255.255.255
denied-peer-ip=$PUBIP
denied-peer-ip=::1
denied-peer-ip=fc00::-fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff
denied-peer-ip=fe80::-febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff
EOF
umask 022
chown root:coturn /etc/coturn/turnserver.conf; chmod 640 /etc/coturn/turnserver.conf
systemctl enable coturn >/dev/null 2>&1
systemctl restart coturn
sleep 1
systemctl is-active --quiet coturn && ok "coturn activo" || { journalctl -u coturn -n 20 --no-pager; die "coturn no arrancó."; }

# ---------------------------------------------------------------
paso "8/9 Firewall"
if [[ -f /etc/csf/csf.conf ]]; then
  add_csf() { # $1=clave $2=puertos
    local cur; cur="$(grep -E "^$1 *=" /etc/csf/csf.conf | head -1 | sed -E 's/^[^"]*"([^"]*)".*/\1/')"
    local new="$cur"
    for p in ${2//,/ }; do [[ ",$new," == *",$p,"* ]] || new="${new:+$new,}$p"; done
    if [[ "$new" != "$cur" ]]; then sed -i -E "s|^($1 *= *\")[^\"]*\"|\1$new\"|" /etc/csf/csf.conf; fi
    return 0
  }
  add_csf TCP_IN "3478,5349"
  add_csf UDP_IN "3478,5349,49160:49200"
  csf -r >/dev/null 2>&1 && ok "CSF actualizado (3478, 5349, 49160-49200 UDP)"
elif systemctl is-active --quiet firewalld; then
  for p in 3478/tcp 3478/udp 5349/tcp 5349/udp 49160-49200/udp; do firewall-cmd -q --permanent --add-port=$p; done
  firewall-cmd -q --reload && ok "firewalld actualizado"
else
  warn "No se detectó CSF ni firewalld: abre manualmente 3478 TCP/UDP, 5349 TCP/UDP y 49160-49200 UDP."
fi
warn "Si tu proveedor tiene firewall externo (panel del VPS), abre allí los mismos puertos."

# ---------------------------------------------------------------
paso "9/9 Verificación final"
sleep 2
if curl -fs --max-time 10 "https://$DOMAIN/api/health" | grep -q '"ok":true'; then ok "https://$DOMAIN responde"; else warn "https://$DOMAIN aún no responde (DNS/SSL pendiente). Prueba en unos minutos."; fi
ss -lnu 2>/dev/null | grep -q ':3478 ' && ok "TURN escuchando en UDP 3478" || warn "TURN no escucha en 3478"

echo -e "\n${G}=== VozLimpia Llamadas instalado ===${N}"
echo "  Abrir:        https://$DOMAIN"
echo "  Estado:       systemctl status $SVC coturn"
echo "  Logs:         journalctl -u $SVC -f   |   /var/log/coturn/turn.log"
echo "  Actualizar:   volver a ejecutar este script"
echo "  Desinstalar:  bash $(dirname "$0")/desinstalar.sh $DOMAIN"
