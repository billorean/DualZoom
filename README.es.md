[English](README.md) | [Español](README.es.md)

# DualZoom

**Zoom óptico tipo trackpad para tu ratón** (*Trackpad pinch-to-zoom for your mouse*)

DualZoom es una utilidad de escritorio open source para Windows que replica el zoom óptico suave (*pinch-to-zoom*) de un Windows Precision Touchpad usando la rueda de un ratón convencional, sin interferir con `Ctrl + Rueda` (zoom discreto) ni con `Shift + Rueda` (desplazamiento horizontal).

---

## Características

* **Disparador por defecto:** `Alt izquierdo + Rueda del ratón` (descarta `AltGr` para no interferir con teclados en español/latinoamericano y evita que al soltar `Alt` se enfoque la barra de menús mediante la tecla virtual no asignada `0xE8`).
* **Disparadores opcionales:** Botones laterales (`xbutton1`, `xbutton2`), clic derecho (`rmb`, preservando el clic derecho normal y el arrastre con botón derecho) y `ctrl_shift`.
* **Física continua y configurable:** Curva logarítmica simétrica (`sensitivity`), suavizado exponencial independiente de la tasa de refresco (`smoothing_ms`), espera de liberación (`gesture_timeout_ms`), inversión opcional (`invert_zoom`) y *re-pinch* automático para acercar o alejar sin tope.
* **Selección automática de motor (`backend = auto`):**
  * En **Windows 11 24H2+**, usa `CreateSyntheticPointerDevice2` (`PT_TOUCHPAD` con `SDCO_TOUCHPAD_GESTURE_ONLY`), emulando un Precision Touchpad nativo.
  * En **Windows 10 (1809+) y Windows 11 < 24H2**, usa automáticamente `CreateSyntheticPointerDevice` (`PT_TOUCH`) como respaldo.
* **Exclusión de aplicaciones (`excluded_apps`):** Desactiva la captura automáticamente cuando el cursor está sobre los ejecutables indicados (por defecto `acad.exe, blender.exe, sketchup.exe`).
* **Bandeja del sistema, OSD y configuración nativa:** Funciona de forma discreta en la bandeja con íconos adaptados a tema claro/oscuro, escalado DPI y estado activo/pausado, indicador flotante en pantalla (OSD) opcional al pausar o reanudar, menú con clic derecho, doble clic para abrir la ventana nativa de configuración, clic medio para pausar/reanudar, recarga en caliente de `config.ini`, autoinicio por usuario (`HKCU\...\Run`) e interfaz en español e inglés con autodetección del idioma de Windows.
* **Modo diagnóstico (`--diagnose`):** Reporta versión real de Windows, modo de almacenamiento (`installed` / `portable`), nivel de integridad/UIPI, DPI del monitor, disponibilidad de motores y configuración efectiva.

---

## Instalación

DualZoom se instala **por usuario** en `%LocalAppData%\Programs\DualZoom`, sin requerir permisos de Administrador.

1. Descarga `DualZoom-<versión>-x64-setup.exe` (o `arm64-setup.exe`) desde [GitHub Releases](https://github.com/billorean/DualZoom/releases).
2. Ejecuta el instalador. Tu configuración se guarda en `%APPDATA%\DualZoom\config.ini`.
3. Al desinstalar se eliminan el ejecutable, el acceso directo y la entrada de autoinicio en el Registro.

También se publican paquetes portables (`DualZoom-<versión>-x64-portable.zip` y `arm64-portable.zip`) junto con `SHA256SUMS.txt`. Incluyen un archivo marcador `portable` junto a `dualzoom.exe` para almacenar `config.ini` en la misma carpeta en lugar de `%APPDATA%\DualZoom` (extráelo en una carpeta con permisos de escritura; el Registro no se modifica salvo que actives explícitamente *Iniciar con Windows*).

---

## Configuración

Puedes ajustar DualZoom desde el menú de bandeja (**Configuración...**) o editando directamente `config.ini` (`%APPDATA%\DualZoom\config.ini`, o junto a `dualzoom.exe` en modo portable) y seleccionando **Recargar configuración**.

```ini
[general]
language = auto                # auto | es | en
autostart = false
pause_hotkey = Ctrl+Alt+Z      # vacío para desactivar
show_osd = true                # indicador en pantalla al pausar/reanudar

[zoom]
trigger = alt                  # alt (Alt izquierdo) | xbutton1 | xbutton2 | rmb | ctrl_shift
backend = auto                 # auto | touchpad | touch
sensitivity = 1.00             # 0.1 a 5.0
smoothing_ms = 80              # 0 a 500
gesture_timeout_ms = 250       # 50 a 2000
invert_zoom = false

[apps]
excluded_apps = acad.exe, blender.exe, sketchup.exe
fallback_apps =                # reservado para v1.x (micro-deltas Ctrl + WM_MOUSEWHEEL)

[updates]
check_updates = false          # planificado para v1.x (consulta pasiva vía WinHTTP)
```

### Opciones de línea de comandos

```text
dualzoom [opciones]
  --minimized                       Inicia discretamente en la bandeja del sistema
  --diagnose                        Muestra diagnóstico de entorno, DPI, UIPI, motor y config.ini
  --backend <auto|touchpad|touch>   Sobreescribe temporalmente el motor de inyección
  --verbose, -v                     Muestra trazas del worker en la consola padre
  --version, -V                     Muestra la versión
  --help, -h                        Muestra la ayuda
```

---

## Limitaciones conocidas

DualZoom funciona íntegramente en modo usuario sobre APIs documentadas de Win32 y tiene límites reales de plataforma que conviene conocer de antemano:

1. **Diferencia entre Windows 11 24H2+ (`PT_TOUCHPAD`) y Windows 10 / Windows 11 < 24H2 (`PT_TOUCH`):**
   * `CreateSyntheticPointerDevice2` (`PT_TOUCHPAD`) solo existe a partir de Windows 11 24H2. En esos equipos los gestos entran por el *pipeline* de Precision Touchpad y funcionan limpiamente incluso sobre reproductores de video web y PWAs.
   * En Windows 10 y Windows 11 anteriores a 24H2, DualZoom recurre automáticamente a `PT_TOUCH` (pantalla táctil sintética). Como los navegadores entregan `PT_TOUCH` como eventos táctiles DOM (`touchstart` / `touchend`), los sitios web con gestos táctiles propios pueden interceptarlos: por ejemplo, en YouTube el zoom sobre el reproductor `<video>` puede quedar bloqueado o disparar saltos de ±10 s con gestos rápidos, y en YouTube Music PWA puede interpretarse como un toque de pausa sobre la miniatura.
2. **Ventanas elevadas (UIPI):**
   * Al instalarse por usuario sin certificado comercial de firma digital (`uiAccess="true"`), el aislamiento de privilegios de Windows (UIPI) impide capturar o inyectar gestos sobre ventanas ejecutadas como Administrador (como el Administrador de tareas, terminales elevadas o software CAD abierto como Administrador).
   * DualZoom detecta y omite automáticamente las ventanas elevadas o protegidas en el *hook* del ratón para que los clics, el *right-drag* y la rueda funcionen con normalidad sin bloquearse.
   * El comando `dualzoom --diagnose` informa directamente si la ventana activa o bajo el cursor está bloqueada por UIPI.
   * Si necesitas específicamente usar zoom sobre ventanas elevadas, puedes crear manualmente una tarea en el **Programador de tareas** de Windows (*Ejecutar con los privilegios más altos*) apuntando a `%LocalAppData%\Programs\DualZoom\dualzoom.exe --minimized`. DualZoom nunca solicita elevación por sí mismo.
3. **Disparadores de botón del ratón y *push-to-talk*:**
   * Al usar `trigger = xbutton1`, `xbutton2` o `rmb`, DualZoom retiene el evento de pulsación (`DOWN`) hasta que sueltas el botón o giras la rueda para evitar navegación atrás/adelante o menús contextuales no deseados. Esto impide mantener pulsado el botón para funciones *push-to-talk* en Discord, VoIP o juegos.
   * Añade esos programas a `excluded_apps` o utiliza un disparador por teclado (`alt` o `ctrl_shift`).
4. **Falsos positivos de antivirus y SmartScreen:**
   * Un binario sin firma digital que registra un *hook* de ratón (`WH_MOUSE_LL`) e inyecta punteros sintéticos puede activar avisos heurísticos en SmartScreen o antivirus de terceros.
   * Para reducir falsos positivos, DualZoom **no** instala *hooks* de teclado (`WH_KEYBOARD_LL`), **no** usa empaquetadores como UPX y **no** descarga ni reemplaza ejecutables automáticamente. Los instaladores oficiales y paquetes portables se compilan en GitHub Actions con hashes `SHA256SUMS.txt` públicos.
5. **Aplicaciones Win32 clásicas sin soporte de gestos:**
   * Programas que ignoran gestos táctiles/touchpad de Windows (como SumatraPDF o utilidades Win32 antiguas) solo responden a `Ctrl + WM_MOUSEWHEEL`. El modo de respaldo por aplicación (`fallback_apps`) está planificado para v1.x.

---

## Arquitectura y compilación desde código fuente

DualZoom está desarrollado en Rust (`edition = "2024"`) con `windows-sys` como única dependencia (sin *runtimes* asíncronos, clientes HTTP externos, librerías de serialización ni frameworks de GUI). La lógica independiente del sistema operativo vive en `src/core/` y el código Win32 en `src/platform/windows/`.

```powershell
# Ejecutar pruebas unitarias y de ciclo de vida RAII
cargo test

# Compilar binario release optimizado
cargo build --release
```

Para generar el instalador por usuario localmente (requiere [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```powershell
iscc /DMyAppVersion=1.1.0 /DMyArch=x64 installer\dualzoom.iss
```

---

## Nota sobre el desarrollo

DualZoom nació para resolver una necesidad cotidiana de flujo de trabajo en escritorio y fue desarrollado con asistencia de IA. Todos los lanzamientos se compilan de forma abierta desde el código fuente en GitHub Actions con pruebas automatizadas; las revisiones de código, reportes de errores y *pull requests* —especialmente en FFI de Win32 y pruebas en ARM64— son bienvenidos.

---

## Licencia

DualZoom es software libre bajo licencia **GNU General Public License v3.0 o posterior (`GPL-3.0-or-later`)**. Consulta [LICENSE](LICENSE) para ver el texto íntegro.
