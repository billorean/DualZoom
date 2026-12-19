# DualZoom — Informe del Spike v0.1

> **DualZoom** — *Trackpad pinch-to-zoom for your mouse* (Zoom óptico tipo trackpad para tu ratón)

Este documento resume las decisiones validadas en el Hito v0.1 antes de construir las capas de configuración persistente, interfaz de bandeja e instalador en v1.0.

## 1. Decisiones técnicas verificadas

* **Motor de inyección (`backend = auto`: `PT_TOUCHPAD` preferente + fallback `PT_TOUCH`):**
  * **Windows 11 24H2+ (`PT_TOUCHPAD`):** `CreateSyntheticPointerDevice2(PT_TOUCHPAD, SDCO_PHYSICAL_SIZE | SDCO_TOUCHPAD_GESTURE_ONLY)` resuelto dinámicamente vía `GetProcAddress` en `user32.dll`. En pruebas reales sobre Brave, YouTube Music PWA y reproductor `<video>` de YouTube eliminó por completo los toques fantasma (pausas y saltos de ±10 s) y permitió hacer zoom directamente encima del video, ya que entra por el pipeline de Precision Touchpad y no dispara eventos DOM `touchstart`/`touchend` de pantalla táctil.
  * **Windows 10 (1809+) y Windows 11 < 24H2 (`PT_TOUCH`):** `CreateSyntheticPointerDevice(PT_TOUCH, 2, POINTER_FEEDBACK_NONE)` se mantiene como respaldo automático cuando `CreateSyntheticPointerDevice2` no está disponible. Su limitación real (sitios web con gestos táctiles propios como YouTube/YouTube Music interceptan `touchstart`) queda documentada con transparencia.
* **Captura de entrada sin *hook* de teclado:** `WH_MOUSE_LL` + ring buffer SPSC estático de 64 ranuras (cero asignaciones en heap en el camino crítico) + evento auto-reset Win32.
  * El hilo *worker* duerme con `WaitForSingleObject(..., INFINITE)` en reposo (0% CPU) y usa `CreateWaitableTimerExW(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION)` solo durante gestos activos, sin alterar la resolución global del reloj (`timeBeginPeriod`).
  * `Alt` izquierdo (`VK_LMENU`) es el único disparador activo en v0.1; se excluyen explícitamente `AltGr`, `Ctrl + Rueda`, `Shift + Rueda` y `Win + Rueda`.
  * La inyección única de la tecla virtual no asignada `0xE8` desde el hilo *worker* evita que soltar `Alt` enfoque la barra de menús.
* **Física exponencial y *re-pinch* (`core/physics.rs`):**
  * Modelo logarítmico $r = r_0 \cdot e^{s}$ con paso base `0.20` por muesca (`~1.22x` / `~0.82x` simétrico con `sensitivity = 1.0`), soporte de deltas fraccionales (`< 120`), suavizado continuo independiente de la tasa de refresco (`smoothing_ms = 80`) y *re-pinch* automático en dos frames (`RepinchEnd` → `RepinchBegin`) con guarda `MIN_REPINCH_REMAINING_LOG` y *touch-slop*.

## 2. Matriz de compatibilidad (Spike v0.1)

| Aplicación / Contexto | Motor probado | Estado | Observaciones |
| :--- | :--- | :--- | :--- |
| **Brave (navegación general)** | `PT_TOUCHPAD` / `PT_TOUCH` | Verificado (OK) | Zoom óptico suave con defaults (`sensitivity=1.0`, `smoothing_ms=80`, `timeout=250`). |
| **YouTube Music PWA (Brave)** | `PT_TOUCHPAD` | Verificado (OK) | Sin pausas accidentales ni toques remanentes. |
| **YouTube Music PWA (Brave)** | `PT_TOUCH` | Limitación de `PT_TOUCH` | Chromium entrega `touchstart`/`touchend` al DOM de la PWA, pudiendo disparar pausa. |
| **Reproductor `<video>` de YouTube** | `PT_TOUCHPAD` | Verificado (OK) | Zoom óptico funciona directamente encima del video sin pausa ni saltos de ±10 s. |
| **Reproductor `<video>` de YouTube** | `PT_TOUCH` | Limitación de `PT_TOUCH` | `.html5-video-player` intercepta pantalla táctil (bloquea pellizco sobre el video y gestos rápidos disparan doble toque ±10 s). |
| **Explorador de archivos** | `PT_TOUCH` | Verificado (OK) | Escala íconos sin activar menú `Alt`. |
| **SumatraPDF / apps Win32 clásicas** | `PT_TOUCH` / `PT_TOUCHPAD` | Limitación esperada | Apps Win32 heredadas suelen ignorar `WM_POINTER`/touchpad; cubiertas por `fallback_apps` en v1.x. |
| **Ventanas elevadas (Administrador)** | Ambos | Limitación esperada (UIPI) | Sin firma comercial ni `uiAccess="true"`, Windows bloquea la inyección sobre procesos elevados. |

## 3. Puerta de decisión hacia Hito v1.0

Criterios para cerrar el Spike v0.1 y comenzar la Fase 1.1 (`config.ini`, filtros, CLI e instancia única):
1. Confirmar que el zoom exponencial + *re-pinch* mantiene la simetría acercar/alejar y funciona sin límites ni saltos en ventanas grandes y pequeñas (incluyendo cerca de bordes).
2. Confirmar los valores por defecto de física (`sensitivity = 1.0`, `smoothing_ms = 80`, `gesture_timeout_ms = 250`).
3. Confirmar `backend = auto` (`PT_TOUCHPAD` prioritario en Windows 11 24H2+ con fallback automático a `PT_TOUCH` en Windows 10 y Windows 11 < 24H2) como política oficial de v1.0.
