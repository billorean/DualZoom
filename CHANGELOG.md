# Changelog

Todos los cambios relevantes de **DualZoom** se documentan en este archivo.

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
