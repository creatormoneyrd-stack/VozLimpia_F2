// Instala VB-Cable desde el sitio oficial, verificando la firma digital antes de ejecutar.
#[cfg(windows)]
pub fn install() -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let dir = std::env::temp_dir().join("vozlimpia_cable");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let inner = dir.join("instalar_cable.ps1");
    let outer = dir.join("elevar.ps1");

    std::fs::write(&inner, r#"
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$t = Join-Path $env:TEMP 'vozlimpia_cable\pkg'
if (Test-Path $t) { Remove-Item $t -Recurse -Force }
New-Item -ItemType Directory -Force $t | Out-Null
$z = Join-Path $t 'cable.zip'
$ok = $false
foreach ($v in '45','43') {
  try { Invoke-WebRequest "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack$v.zip" -OutFile $z -UseBasicParsing; $ok = $true; break } catch {}
}
if (-not $ok) { exit 2 }
Expand-Archive $z (Join-Path $t 'x') -Force
$s = Join-Path $t 'x\VBCABLE_Setup_x64.exe'
$g = Get-AuthenticodeSignature $s
if ($g.Status -ne 'Valid' -or $g.SignerCertificate.Subject -notmatch 'Burel|VB-Audio') { exit 3 }
Start-Process $s -ArgumentList '-i','-h' -Wait
exit 0
"#).map_err(|e| e.to_string())?;

    std::fs::write(&outer, format!(r#"
try {{
  $p = Start-Process powershell -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile -ExecutionPolicy Bypass -File "{}"'
  exit $p.ExitCode
}} catch {{ exit 1 }}
"#, inner.display())).map_err(|e| e.to_string())?;

    let st = std::process::Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&outer)
        .creation_flags(CREATE_NO_WINDOW)
        .status().map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&dir);
    match st.code() {
        Some(0) => Ok("Micrófono virtual instalado. REINICIA la PC para activarlo.".into()),
        Some(1) => Err("Instalación cancelada (no se aceptaron permisos de administrador).".into()),
        Some(2) => Err("No se pudo descargar VB-Cable. Revisa la conexión o descárgalo de vb-audio.com/Cable".into()),
        Some(3) => Err("Firma digital de VB-Cable NO válida. Instalación bloqueada por seguridad.".into()),
        c => Err(format!("Error en la instalación (código {c:?}).")),
    }
}

#[cfg(not(windows))]
pub fn install() -> Result<String, String> {
    Err("Solo disponible en Windows.".into())
}
