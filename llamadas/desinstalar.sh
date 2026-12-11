#!/bin/bash
# VozLimpia Llamadas - desinstalador. Uso: bash desinstalar.sh llamadas.tudominio.com
set -uo pipefail
DOMAIN="${1:-}"; [[ -z "$DOMAIN" ]] && read -rp "Subdominio instalado: " DOMAIN
[[ $EUID -eq 0 ]] || { echo "Ejecuta como root"; exit 1; }
CPUSER="$(/scripts/whoowns "$DOMAIN" 2>/dev/null || awk -F': ' -v d="$DOMAIN" '$1==d{print $2}' /etc/userdomains)"

systemctl disable --now vozlimpia-llamadas 2>/dev/null
rm -f /etc/systemd/system/vozlimpia-llamadas.service; systemctl daemon-reload
rm -rf /opt/vozlimpia-llamadas /etc/vozlimpia
if [[ -n "$CPUSER" ]]; then
  rm -f "/etc/apache2/conf.d/userdata/ssl/2_4/$CPUSER/$DOMAIN/vozlimpia.conf" "/etc/apache2/conf.d/userdata/std/2_4/$CPUSER/$DOMAIN/vozlimpia.conf"
  /scripts/rebuildhttpdconf >/dev/null 2>&1 && /scripts/restartsrv_httpd >/dev/null 2>&1
fi
rm -f /etc/cron.d/vozlimpia-turn-cert /usr/local/sbin/vozlimpia-turn-cert
read -rp "¿Desinstalar también coturn? (s/N): " r
if [[ "${r,,}" == "s" ]]; then
  systemctl disable --now coturn 2>/dev/null; dnf -y -q remove coturn >/dev/null 2>&1
  rm -rf /etc/coturn/certs
fi
userdel vozlimpia 2>/dev/null
echo "Listo. Puertos de firewall (3478, 5349, 49160-49200) quedan abiertos: ciérralos en CSF si ya no los usas."
