# Changelog

Todos los cambios relevantes de **DualZoom** se documentan en este archivo.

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
