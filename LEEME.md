# VozLimpia

Supresión de ruido para llamadas (tipo Krisp), 100 % local, solo CPU.

## Instalar
1. Pestaña **Releases** → descargar `VozLimpia_x.y.z_x64-setup.exe` → ejecutar.
2. Si la app avisa "Falta el micrófono virtual": botón **Instalar micrófono virtual** → aceptar permiso → **reiniciar la PC**.
3. En Zoom / Meet / Discord / WhatsApp: micrófono = **CABLE Output (VB-Audio Virtual Cable)**.

## Uso
- Icono junto al reloj: clic = abrir panel, clic derecho = activar/desactivar/salir.
- Motor **Ligero** (RNNoise) o **Calidad** (DeepFilterNet 3).
- **Solo mi voz**: silencia todo lo que esté por debajo del umbral (voces lejanas, ruido en pausas).
- **Escucharme**: prueba en audífonos.

## Publicar nueva versión
Subir el número de versión en `src-tauri/tauri.conf.json` y hacer push a `main`. GitHub compila y crea el Release solo.

## Licencias
RNNoise (BSD), DeepFilterNet (MIT/Apache-2.0), Tauri (MIT/Apache-2.0).
VB-Cable es donationware de VB-Audio: uso interno libre; para vender la app se requiere licencia o driver propio.
