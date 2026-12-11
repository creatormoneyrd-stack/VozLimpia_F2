# VozLimpia Llamadas (B1)

Llamadas de voz sin ruido por enlace. Audio cifrado de dispositivo a dispositivo (WebRTC), filtro RNNoise en el navegador.

## Requisitos
- VPS con WHM/cPanel y acceso root (AlmaLinux/Rocky/CloudLinux 8 o 9).
- Un subdominio creado en cPanel (ej. `llamadas.tudominio.com`) con su DNS apuntando al VPS y certificado AutoSSL emitido.

## Instalar / actualizar (como root, en Terminal de WHM)
```bash
cd /root && rm -rf vozlimpia && mkdir vozlimpia && curl -fsSL https://github.com/creatormoneyrd-stack/VozLimpia_F2/archive/refs/heads/main.tar.gz | tar xz -C vozlimpia --strip-components=1 && bash vozlimpia/llamadas/instalar.sh llamadas.tudominio.com
```

## Puertos que se abren
3478 TCP/UDP, 5349 TCP/UDP, 49160-49200 UDP (TURN). El instalador los abre en CSF o firewalld; si el proveedor tiene firewall externo, ábrelos allí también.

## Desinstalar
```bash
bash /root/vozlimpia/llamadas/desinstalar.sh llamadas.tudominio.com
```
