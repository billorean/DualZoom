# Changelog

Todos los cambios relevantes de **DualZoom** se documentan en este archivo.

## [1.1.0] — 2026-12-23

### Añadido
* **Indicador en pantalla (OSD) al pausar o reanudar:** ventana flotante nativa Win32 (*layered*, *topmost*, no activable y *click-through*) con pill oscuro antialiasing (`#181818`), borde sutil (`#3F3F3F`), punto de estado (`#2D8CFF` activo / `#8C8C8C` pausado), tipografía `Segoe UI` escalada por DPI en el monitor bajo el cursor y desvanecimiento suave tras 1050 ms. Muestra `DualZoom Activo` / `DualZoom Pausado` (o `DualZoom Active` / `DualZoom Paused` en inglés) al alternar mediante atajo global, clic medio en bandeja o menú contextual.
* **Control de OSD en Configuración y `config.ini`:** nueva clave `show_osd = true` bajo `[general]` (retrocompatible con archivos `config.ini` de `v1.0.x`) y casilla **Mostrar OSD al pausar/reanudar** en la ventana de Configuración (`500 × 506` px lógicos).
* **Modo portable real:** cuando existe un archivo marcador `portable` (`portable.txt`) o un `config.ini` junto a `dualzoom.exe`, DualZoom lee y guarda `config.ini` en esa misma carpeta en lugar de `%APPDATA%\DualZoom\config.ini`, evita heredar o modificar entradas de autoinicio ajenas en `HKCU\...\Run` cuando `autostart = false`, e informa el modo activo (`portable` / `installed`) en `--diagnose` y `--verbose`.

### Mejorado
* **Empaquetado portable:** `.github/workflows/release.yml` incluye el archivo marcador `portable` dentro de `DualZoom-<versión>-<arch>-portable.zip` para que los paquetes portables funcionen sin tocar `%APPDATA%` desde el primer arranque.
* **Mensajes de error de guardado:** el aviso al fallar la escritura de `config.ini` muestra la ruta real de la carpeta de configuración activa (portable o `%APPDATA%\DualZoom`).

## [1.0.1] — 2026-12-19

### Corregido
* **Seguridad de memoria en bandeja y ventana de Configuración:** se encapsuló `AppState` en `RefCell` en `tray_wnd_proc` para eliminar *aliasing* mutable ante mensajes reentrantes de `TrackPopupMenuEx`/`MessageBoxW`/`ShellExecuteW`, y se extraen los datos de `SettingsWndState` antes de llamar a `DestroyWindow` en `handle_save`.
* **Reasignación segura de handles GDI en `WM_DPICHANGED`:** `HFONT`, `HICON` y los íconos de bandeja anteriores ahora se liberan únicamente después de aplicar los nuevos con `WM_SETFONT`, `WM_SETICON` y `Shell_NotifyIconW`.
* **Temporización de inyección en `worker`:** se evita emitir `UPDATE` y `UP` en el mismo milisegundo al concluir la fase `Settling`, y el bucle de física aplica *throttling* a ~125 Hz ante ruedas de alta resolución drenando `EVENT_QUEUE` sin saturar `InjectSyntheticPointerInput`.
* ***Re-pinch* con baja sensibilidad o micro-deltas:** al alcanzar el borde del segmento durante un gesto activo, se conserva `target_log` para que sucesivas muescas pequeñas acumulen excedente hasta disparar *re-pinch*.
* **Cancelación y botón sostenido en `WH_MOUSE_LL`:** se añadió una bandera atómica `CANCEL_PENDING` inmune a saturación de `SpscQueue` (además de reservar 4 ranuras para eventos de control al encolar rueda), `ButtonTriggerMachine::cancel_hold()` suprime el `UP` huérfano tras un reset externo y la rueda con disparador de botón también evalúa exclusión/UIPI bajo el cursor.
* **Persistencia atómica de `config.ini` y `autostart`:** las escrituras usan archivo temporal y `rename`; `update_autostart_setting` actualiza o inserta `autostart` dentro de `[general]` (no al final del archivo); y al arrancar se corrigen rutas obsoletas o entradas residuales del Registro.
* **Detección de apps UWP/MSIX, rutas largas y caché de ventanas:** `window_watch` y `--diagnose` resuelven el proceso hijo `CoreWindow` tras `ApplicationFrameHost.exe`, amplían el buffer a 1024 unidades UTF-16 y usan un caché lock-free de 8 ranuras validado por `(HWND, PID)`.
* **Consistencia de idiomas y errores visibles:** warnings de `Config::parse_ini` y errores de `ParsedHotkey::parse` en inglés uniforme para `--diagnose`; errores de arranque, guardado, recarga y apertura de `config.ini` mostrados en `MessageBoxW` localizados en build `release`.
* **Serialización de pruebas:** los tests que instalan el singleton `MouseHook` ahora se serializan mediante mutex de pruebas para evitar condiciones de carrera.

### Mejorado
* **Campo multilínea de "Apps excluidas" con ajuste de línea:** el recuadro de `excluded_apps` ocupa el ancho completo de la ventana (~4–5 líneas visibles con scroll vertical y *word wrap* automático), `AppFilter::from_list_str` acepta saltos de línea (`\r`/`\n`) filtrando caracteres de control y la ventana se amplió a `500 × 474` px lógicos para evitar recortes en etiquetas en inglés.
* **Validación y accesibilidad en Configuración:** validación explícita de rangos con mensaje específico y foco en el campo erróneo, aviso de conflicto de atajo en el idioma recién guardado, mnemónicos (`&Guardar`, `&Cancelar`, `&Restablecer`), soporte `Ctrl+A` en campos `EDIT`, verificación de `BN_CLICKED` y sincronización del checkbox de autoinicio con la bandeja.
* **Empaquetado, DPI y metadatos:** se añadió `README.es.md` al instalador Inno Setup, se eliminaron los íconos no usados `2..5` de `assets/dualzoom.rc`, `build.rs` genera `dualzoom.manifest` sincronizado con `Cargo.toml` y falla de forma explícita si no puede incrustar recursos, `WM_SETTINGCHANGE` se filtra a `ImmersiveColorSet`, los tamaños de ícono y `SM_CXDRAG` usan `GetSystemMetricsForDpi`, `LanguageSetting::parse` acepta prefijos `es-`/`en-` y CLI admite `--backend=<valor>`.

## [1.0.0] — 2026-12-19

### Corregido
* **Bypass automático de ventanas elevadas (UIPI):** `WH_MOUSE_LL` ahora omite automáticamente ventanas con mayor nivel de integridad o procesos protegidos (`ERROR_ACCESS_DENIED`) incluso con `excluded_apps` vacío, evitando bloquear clics o rueda en apps ejecutadas como Administrador. `--diagnose` reporta correctamente `uipi_blocked=true` ante `ERROR_ACCESS_DENIED`.
* **Cancelación por `touch_slop_span` y *re-pinch* dinámico:** la guarda anti-tap aplica únicamente a `PT_TOUCH` (en `PT_TOUCHPAD` el gesto siempre finaliza con `UP`), se ajustó la geometría táctil para funcionar con sensibilidades bajas (`0.3`–`0.5`) en ambos sentidos y el umbral de *re-pinch* se deriva dinámicamente de la geometría.
* **Doble clic en la bandeja del sistema:** se reservó `WM_RBUTTONUP | WM_CONTEXTMENU` para el menú contextual (con **Configuración...** en negrita como acción por defecto), dejando `WM_LBUTTONDBLCLK` libre para abrir Configuración y `WM_MBUTTONUP` para pausar/reanudar.
* **Geometría de ventanas hijas en `PT_TOUCH`:** `target_client_rect_at` normaliza al ancestro raíz (`GA_ROOT`), intersecta el área cliente con el monitor activo y aplica respaldo al área de trabajo en ventanas demasiado pequeñas.
* **Compatibilidad MSRV `1.85`:** se reemplazó `is_multiple_of(4)` (Rust 1.87) por `% 4 != 0` en `build.rs`.
* **Sincronización de `autostart`:** al crear `config.ini` por primera vez, se inicializa `autostart` con el estado real del Registro (`HKCU\...\Run`).

### Mejorado
* **Asentamiento breve al soltar el disparador:** nueva fase `Settling` acotada (`min(smoothing_ms, 90 ms)`) para completar giros rápidos sin cortes abruptos, preservando la cancelación inmediata ante `Esc`, clic, cambio de ventana, bloqueo o pausa.
* **Retroalimentación de `pause_hotkey`:** el menú de bandeja muestra el atajo solo si se registró correctamente; guardar un atajo en conflicto desde Configuración muestra una advertencia y `--diagnose` prueba el registro real.
* **Segunda instancia con respuesta visual:** ejecutar DualZoom nuevamente (sin `--minimized`) cuando ya corre en segundo plano abre o enfoca la ventana de Configuración vía `WM_APP_SHOW_SETTINGS`.
* **Ventana de Configuración y `config.ini`:** se asignó `IDC_ARROW` como cursor de clase, se añadió manejo de `WM_DPICHANGED` con `AdjustWindowRectExForDpi` y se localizaron los comentarios generados en `config.ini` según el idioma activo.
* **Consistencia interna y CLI en inglés:** `WorkerHandle::active_backend()` usa `Arc<AtomicU8>` actualizado tras recargas en caliente; toda la salida CLI (`--help`, `--version`, `--diagnose`, errores de argumentos y trazas `--verbose`) está en inglés uniforme; `TouchpadInjector::end` conserva `POINTER_FLAG_CONFIDENCE` con respaldo automático a `POINTER_FLAG_UP` (verificado en Windows 11 26H2).
* **CI, metadatos y distribución:** `build.rs` genera `version.h` desde `Cargo.toml` para sincronizar `assets/dualzoom.rc`; `.github/workflows/release.yml` añade `cargo fmt --check`, `cargo clippy -D warnings`, validación de `FileVersion`/`ProductVersion` en `x64` y `arm64`, permisos mínimos con job `release` separado y paquetes portables `.zip` en `SHA256SUMS.txt`.
* **Limpieza del repositorio:** se eliminó `scripts/generate_icons.py` y la carpeta vacía `scripts/`.

## [1.0.0-rc.1] — 2026-12-19 (Pre-release)

### Añadido
* Motor de inyección automática `backend = auto`: utiliza `CreateSyntheticPointerDevice2` (`PT_TOUCHPAD` con `SDCO_TOUCHPAD_GESTURE_ONLY`) en Windows 11 24H2+ y aplica respaldo automático a `CreateSyntheticPointerDevice` (`PT_TOUCH`) en Windows 10 (1809+) y Windows 11 < 24H2.
* Captura global `WH_MOUSE_LL` sin asignaciones en el camino crítico mediante ring buffer SPSC lock-free y hilo *worker* con `WaitForSingleObject(..., INFINITE)` en reposo y `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` durante gestos activos.
* Física logarítmica simétrica (`sensitivity`), suavizado temporal exponencial (`smoothing_ms`), espera de liberación (`gesture_timeout_ms`), inversión (`invert_zoom`), soporte para ruedas de alta resolución (`delta < 120`) y *re-pinch* automático en dos frames con guarda *touch-slop*.
* Disparador por defecto `Alt izquierdo + Rueda` con mitigación de foco de menú (*mask key* `0xE8`, preservando `AltGr`, `Ctrl + Rueda` y `Shift + Rueda`) más disparadores opcionales (`xbutton1`, `xbutton2`, `rmb` con preservación de *right-drag*, y `ctrl_shift`).
* Exclusión automática de aplicaciones (`excluded_apps`, por defecto `acad.exe, blender.exe, sketchup.exe`) evaluada sobre la ventana bajo el cursor y pre-calentada con `EVENT_SYSTEM_FOREGROUND`.
* Atajo global de pausa/reanudación mediante `RegisterHotKey` (sin *hook* de teclado) y liberación determinística ante bloqueo de sesión (`Win+L`), suspensión y apagado/cierre de sesión (`WM_QUERYENDSESSION`).
* Bandeja del sistema con íconos geométricos multi-DPI adaptativos a tema claro/oscuro y estado activo/pausado, recuperación ante reinicio de `explorer.exe` (`TaskbarCreated`), recarga en caliente de `%APPDATA%\DualZoom\config.ini`, ventana nativa Win32 de configuración e interfaz embebida en español e inglés.
* Autoinicio por usuario en `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (`--minimized`), control de instancia única (`Local\DualZoom_SingleInstance`) y diagnóstico completo (`--diagnose` con detección real de versión de Windows e integridad UIPI).
* Script `build.rs` en Rust puro para incrustar `app.ico`, `dualzoom.manifest` (`PerMonitorV2` + `Common-Controls v6`) y `VS_VERSIONINFO`, instalador por usuario Inno Setup (`%LocalAppData%\Programs\DualZoom`) y workflow de GitHub Actions para `x86_64` y `ARM64`.
