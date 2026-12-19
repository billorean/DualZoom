use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_PROC_NOT_FOUND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::HMONITOR;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::Controls::{
    CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE,
    POINTER_FEEDBACK_MODE, POINTER_FEEDBACK_NONE, POINTER_TYPE_INFO, POINTER_TYPE_INFO_0,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    SendInput,
};
use windows_sys::Win32::UI::Input::Pointer::{
    InjectSyntheticPointerInput, POINTER_FLAG_CANCELED, POINTER_FLAG_CONFIDENCE, POINTER_FLAG_DOWN,
    POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE,
    POINTER_FLAGS, POINTER_INFO, POINTER_TOUCH_INFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    POINTER_INPUT_TYPE, PT_TOUCH, PT_TOUCHPAD, TOUCH_FLAG_NONE, TOUCH_MASK_CONTACTAREA, XBUTTON1,
    XBUTTON2,
};

use super::WinError;
use crate::core::config::BackendSetting;
use crate::core::state::MouseButton;
use crate::platform::{PinchBackend, PinchInjector, Point2i, Rect2i};

/// Marca única en `dwExtraInfo` para distinguir eventos sintéticos emitidos por DualZoom.
pub const DUALZOOM_EXTRA_INFO: usize = 0x445A_4D31; // "DZM1"

/// Código virtual no asignado en `WinUser.h` usado como *mask key* para evitar que soltar `Alt`
/// active la barra de menús de la ventana activa.
const VK_ALT_MASK: u16 = 0xE8;

const CONTACT_HALF_SIZE_PX: i32 = 2;

/// Dimensiones físicas virtuales del Precision Touchpad sintético en unidades HIMETRIC
/// (0.01 mm por unidad: 100 mm x 60 mm).
pub const TOUCHPAD_WIDTH_HIMETRIC: i32 = 10_000;
pub const TOUCHPAD_HEIGHT_HIMETRIC: i32 = 6_000;

const SDCO_PHYSICAL_SIZE: u32 = 0x1;
const SDCO_TOUCHPAD_GESTURE_ONLY: u32 = 0x2;

/// Definición ABI exacta de `SYNTHETIC_DEVICE_CREATION_PARAMS` (`winuser.h`, Win11 24H2+).
#[repr(C)]
struct SyntheticDeviceCreationParams {
    pointer_type: POINTER_INPUT_TYPE,
    max_count: u32,
    feedback_mode: POINTER_FEEDBACK_MODE,
    h_monitor: HMONITOR,
    device_width: u32,
    device_height: u32,
    options: u32,
}

type CreateSyntheticPointerDevice2Fn =
    unsafe extern "system" fn(*const SyntheticDeviceCreationParams) -> HSYNTHETICPOINTERDEVICE;

/// Inyector RAII basado en `CreateSyntheticPointerDevice(PT_TOUCH)` (Windows 10 1809+ y Windows 11).
pub struct TouchInjector {
    handle: HSYNTHETICPOINTERDEVICE,
    active: bool,
    last_points: [Point2i; 2],
}

impl TouchInjector {
    pub fn new() -> Result<Self, WinError> {
        // SAFETY: Todos los parámetros son constantes válidas de Win32 (`maxCount = 2` dentro de
        // `1..=MAX_TOUCH_COUNT`, `PT_TOUCH`, `POINTER_FEEDBACK_NONE`).
        let handle = unsafe { CreateSyntheticPointerDevice(PT_TOUCH, 2, POINTER_FEEDBACK_NONE) };
        if handle.is_null() {
            return Err(WinError::last("CreateSyntheticPointerDevice(PT_TOUCH)"));
        }
        Ok(Self {
            handle,
            active: false,
            last_points: [Point2i::default(); 2],
        })
    }

    fn inject_pair(
        &mut self,
        p1: Point2i,
        p2: Point2i,
        flags: POINTER_FLAGS,
    ) -> Result<(), WinError> {
        let contacts = [
            build_touch_contact(0, p1, flags),
            build_touch_contact(1, p2, flags),
        ];

        // SAFETY: `self.handle` es un handle válido no nulo poseído por `self`, y `contacts`
        // es un arreglo inicializado de exactamente 2 elementos `POINTER_TYPE_INFO`.
        let ok = unsafe { InjectSyntheticPointerInput(self.handle, contacts.as_ptr(), 2) };
        if ok == 0 {
            return Err(WinError::last("InjectSyntheticPointerInput(PT_TOUCH)"));
        }
        self.last_points = [p1, p2];
        Ok(())
    }
}

impl PinchInjector for TouchInjector {
    type Error = WinError;

    fn backend(&self) -> PinchBackend {
        PinchBackend::Touch
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn begin(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        if self.active {
            self.cancel();
        }
        let flags = POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT;
        self.inject_pair(p1, p2, flags)?;
        self.active = true;
        Ok(())
    }

    fn update(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        if !self.active {
            return self.begin(p1, p2);
        }
        let flags = POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT;
        self.inject_pair(p1, p2, flags)
    }

    fn end(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        if !self.active {
            return Ok(());
        }
        let res = self.inject_pair(p1, p2, POINTER_FLAG_UP);
        self.active = false;
        res
    }

    fn cancel(&mut self) {
        if !self.active {
            return;
        }
        let [p1, p2] = self.last_points;
        // Intenta cancelar limpiamente; si el subsistema rechaza CANCELED, fuerza UP simple.
        if self
            .inject_pair(p1, p2, POINTER_FLAG_UP | POINTER_FLAG_CANCELED)
            .is_err()
        {
            let _ = self.inject_pair(p1, p2, POINTER_FLAG_UP);
        }
        self.active = false;
    }
}

impl Drop for TouchInjector {
    fn drop(&mut self) {
        self.cancel();
        if !self.handle.is_null() {
            // SAFETY: `self.handle` fue creado por `CreateSyntheticPointerDevice` y solo se
            // destruye una vez aquí antes de ponerlo en nulo.
            unsafe {
                DestroySyntheticPointerDevice(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

/// Inyector RAII experimental basado en `CreateSyntheticPointerDevice2(PT_TOUCHPAD)` (Win11 24H2+).
///
/// Resuelve el símbolo dinámicamente en `user32.dll` para mantener compatibilidad binaria con
/// Windows 10 y versiones anteriores de Windows 11.
pub struct TouchpadInjector {
    handle: HSYNTHETICPOINTERDEVICE,
    active: bool,
    last_points: [Point2i; 2],
}

impl TouchpadInjector {
    /// Superficie lógica del touchpad virtual en unidades HIMETRIC.
    pub const fn surface_rect() -> Rect2i {
        Rect2i::new(0, 0, TOUCHPAD_WIDTH_HIMETRIC, TOUCHPAD_HEIGHT_HIMETRIC)
    }

    /// Centro del touchpad virtual en unidades HIMETRIC.
    pub const fn surface_center() -> Point2i {
        Point2i::new(TOUCHPAD_WIDTH_HIMETRIC / 2, TOUCHPAD_HEIGHT_HIMETRIC / 2)
    }

    /// Comprueba si `user32.dll` exporta `CreateSyntheticPointerDevice2` en este sistema.
    pub fn is_available() -> bool {
        resolve_create_synthetic_pointer_device2().is_some()
    }

    pub fn new() -> Result<Self, WinError> {
        let Some(create_fn) = resolve_create_synthetic_pointer_device2() else {
            return Err(WinError::from_code(
                "GetProcAddress(CreateSyntheticPointerDevice2)",
                ERROR_PROC_NOT_FOUND,
            ));
        };

        let params = SyntheticDeviceCreationParams {
            pointer_type: PT_TOUCHPAD,
            max_count: 2,
            feedback_mode: POINTER_FEEDBACK_NONE,
            h_monitor: ptr::null_mut(),
            device_width: TOUCHPAD_WIDTH_HIMETRIC as u32,
            device_height: TOUCHPAD_HEIGHT_HIMETRIC as u32,
            options: SDCO_PHYSICAL_SIZE | SDCO_TOUCHPAD_GESTURE_ONLY,
        };

        // SAFETY: `create_fn` proviene de `GetProcAddress` de `user32.dll` con firma Win32 exacta
        // y `params` cumple todas las restricciones documentadas para `PT_TOUCHPAD`.
        let handle = unsafe { create_fn(&params) };
        if handle.is_null() {
            return Err(WinError::last("CreateSyntheticPointerDevice2(PT_TOUCHPAD)"));
        }

        Ok(Self {
            handle,
            active: false,
            last_points: [Self::surface_center(); 2],
        })
    }

    fn inject_pair(
        &mut self,
        p1: Point2i,
        p2: Point2i,
        flags: POINTER_FLAGS,
    ) -> Result<(), WinError> {
        let contacts = [
            build_touchpad_contact(0, p1, flags),
            build_touchpad_contact(1, p2, flags),
        ];

        // SAFETY: `self.handle` es un handle válido no nulo y `contacts` contiene 2 entradas válidas.
        let ok = unsafe { InjectSyntheticPointerInput(self.handle, contacts.as_ptr(), 2) };
        if ok == 0 {
            return Err(WinError::last("InjectSyntheticPointerInput(PT_TOUCHPAD)"));
        }
        self.last_points = [p1, p2];
        Ok(())
    }
}

impl PinchInjector for TouchpadInjector {
    type Error = WinError;

    fn backend(&self) -> PinchBackend {
        PinchBackend::Touchpad
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn begin(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        if self.active {
            self.cancel();
        }
        let flags = POINTER_FLAG_DOWN
            | POINTER_FLAG_INRANGE
            | POINTER_FLAG_INCONTACT
            | POINTER_FLAG_CONFIDENCE;
        self.inject_pair(p1, p2, flags)?;
        self.active = true;
        Ok(())
    }

    fn update(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        if !self.active {
            return self.begin(p1, p2);
        }
        let flags = POINTER_FLAG_UPDATE
            | POINTER_FLAG_INRANGE
            | POINTER_FLAG_INCONTACT
            | POINTER_FLAG_CONFIDENCE;
        self.inject_pair(p1, p2, flags)
    }

    fn end(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        if !self.active {
            return Ok(());
        }
        // Verificado en Windows 11 26H2 (Build 26300): `PT_TOUCHPAD` acepta
        // `POINTER_FLAG_UP | POINTER_FLAG_CONFIDENCE` para evitar descartes por palm rejection;
        // si una compilación anterior lo rechaza, cae inmediatamente a `POINTER_FLAG_UP`.
        let res = match self.inject_pair(p1, p2, POINTER_FLAG_UP | POINTER_FLAG_CONFIDENCE) {
            Ok(()) => Ok(()),
            Err(_) => self.inject_pair(p1, p2, POINTER_FLAG_UP),
        };
        self.active = false;
        res
    }

    fn cancel(&mut self) {
        if !self.active {
            return;
        }
        let [p1, p2] = self.last_points;
        if self
            .inject_pair(p1, p2, POINTER_FLAG_UP | POINTER_FLAG_CANCELED)
            .is_err()
        {
            let _ = self.inject_pair(p1, p2, POINTER_FLAG_UP);
        }
        self.active = false;
    }
}

impl Drop for TouchpadInjector {
    fn drop(&mut self) {
        self.cancel();
        if !self.handle.is_null() {
            // SAFETY: `self.handle` fue creado por `CreateSyntheticPointerDevice2` y solo se
            // libera una vez aquí.
            unsafe {
                DestroySyntheticPointerDevice(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

/// Resuelve el motor efectivo a partir de la preferencia de configuración y las capacidades reales del SO.
pub fn resolve_backend(setting: BackendSetting) -> PinchBackend {
    match setting {
        BackendSetting::Touch => PinchBackend::Touch,
        BackendSetting::Auto | BackendSetting::Touchpad => {
            if TouchpadInjector::is_available() && TouchpadInjector::new().is_ok() {
                PinchBackend::Touchpad
            } else {
                PinchBackend::Touch
            }
        }
    }
}

/// Inyector unificado para seleccionar dinámicamente `PT_TOUCH` o `PT_TOUCHPAD` sin costo de heap.
pub enum ActiveInjector {
    Touch(TouchInjector),
    Touchpad(TouchpadInjector),
}

impl ActiveInjector {
    pub fn new(backend: PinchBackend) -> Result<Self, WinError> {
        match backend {
            PinchBackend::Touch => Ok(Self::Touch(TouchInjector::new()?)),
            PinchBackend::Touchpad => Ok(Self::Touchpad(TouchpadInjector::new()?)),
        }
    }

    /// Inicializa según `BackendSetting`: en modo `Auto` (o `Touchpad` sin soporte del SO),
    /// prioriza `PT_TOUCHPAD` y cae automáticamente a `PT_TOUCH` si no está disponible o falla.
    pub fn new_for_setting(setting: BackendSetting) -> Result<Self, WinError> {
        match setting {
            BackendSetting::Touch => Self::new(PinchBackend::Touch),
            BackendSetting::Auto | BackendSetting::Touchpad => {
                if TouchpadInjector::is_available() {
                    if let Ok(inj) = TouchpadInjector::new() {
                        return Ok(Self::Touchpad(inj));
                    }
                }
                Self::new(PinchBackend::Touch)
            }
        }
    }
}

impl PinchInjector for ActiveInjector {
    type Error = WinError;

    fn backend(&self) -> PinchBackend {
        match self {
            Self::Touch(i) => i.backend(),
            Self::Touchpad(i) => i.backend(),
        }
    }

    fn is_active(&self) -> bool {
        match self {
            Self::Touch(i) => i.is_active(),
            Self::Touchpad(i) => i.is_active(),
        }
    }

    fn begin(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        match self {
            Self::Touch(i) => i.begin(p1, p2),
            Self::Touchpad(i) => i.begin(p1, p2),
        }
    }

    fn update(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        match self {
            Self::Touch(i) => i.update(p1, p2),
            Self::Touchpad(i) => i.update(p1, p2),
        }
    }

    fn end(&mut self, p1: Point2i, p2: Point2i) -> Result<(), Self::Error> {
        match self {
            Self::Touch(i) => i.end(p1, p2),
            Self::Touchpad(i) => i.end(p1, p2),
        }
    }

    fn cancel(&mut self) {
        match self {
            Self::Touch(i) => i.cancel(),
            Self::Touchpad(i) => i.cancel(),
        }
    }
}

/// Envía una pulsación sintética (down + up) de la tecla virtual no asignada `0xE8`.
///
/// Debe llamarse únicamente desde el hilo *worker* (nunca dentro del callback de `WH_MOUSE_LL`)
/// al iniciar un gesto disparado por `Alt` izquierdo, evitando que al soltar `Alt` la ventana
/// activa enfoque su barra de menús.
pub fn send_alt_mask_key() -> Result<(), WinError> {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ALT_MASK,
                    wScan: 0,
                    dwFlags: 0,
                    time: 0,
                    dwExtraInfo: DUALZOOM_EXTRA_INFO,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ALT_MASK,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: DUALZOOM_EXTRA_INFO,
                },
            },
        },
    ];

    // SAFETY: `inputs` contiene exactamente 2 estructuras `INPUT` inicializadas con `size_of::<INPUT>()`.
    let sent = unsafe { SendInput(2, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent != 2 {
        return Err(WinError::last("SendInput(alt_mask_key)"));
    }
    Ok(())
}

/// Re-inyecta únicamente la pulsación `DOWN` de un botón de ratón (p. ej. al iniciar *right-drag*
/// con `RMB`) marcada con `DUALZOOM_EXTRA_INFO` para que el propio *hook* la ignore.
pub fn reinject_mouse_button_down(button: MouseButton) -> Result<(), WinError> {
    let (down_flag, _, mouse_data) = mouse_button_flags(button);
    let input = build_mouse_button_input(down_flag, mouse_data);
    // SAFETY: `input` es una estructura `INPUT` inicializada de tamaño `size_of::<INPUT>()`.
    let sent = unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
    if sent != 1 {
        return Err(WinError::last("SendInput(reinject_mouse_button_down)"));
    }
    Ok(())
}

/// Re-inyecta un clic completo (`DOWN + UP`) de un botón usado como disparador cuando el usuario
/// hizo clic normal sin girar la rueda, marcado con `DUALZOOM_EXTRA_INFO`.
pub fn reinject_mouse_button_click(button: MouseButton) -> Result<(), WinError> {
    let (down_flag, up_flag, mouse_data) = mouse_button_flags(button);
    let inputs = [
        build_mouse_button_input(down_flag, mouse_data),
        build_mouse_button_input(up_flag, mouse_data),
    ];
    // SAFETY: `inputs` contiene 2 estructuras `INPUT` válidas.
    let sent = unsafe { SendInput(2, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent != 2 {
        return Err(WinError::last("SendInput(reinject_mouse_button_click)"));
    }
    Ok(())
}

const fn mouse_button_flags(button: MouseButton) -> (u32, u32, u32) {
    match button {
        MouseButton::Rmb => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        MouseButton::XButton1 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1 as u32),
        MouseButton::XButton2 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2 as u32),
    }
}

const fn build_mouse_button_input(dw_flags: u32, mouse_data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data,
                dwFlags: dw_flags,
                time: 0,
                dwExtraInfo: DUALZOOM_EXTRA_INFO,
            },
        },
    }
}

fn empty_pointer_info(
    pointer_type: POINTER_INPUT_TYPE,
    pointer_id: u32,
    flags: POINTER_FLAGS,
) -> POINTER_INFO {
    POINTER_INFO {
        pointerType: pointer_type,
        pointerId: pointer_id,
        frameId: 0,
        pointerFlags: flags,
        sourceDevice: ptr::null_mut(),
        hwndTarget: ptr::null_mut(),
        ptPixelLocation: POINT { x: 0, y: 0 },
        ptHimetricLocation: POINT { x: 0, y: 0 },
        ptPixelLocationRaw: POINT { x: 0, y: 0 },
        ptHimetricLocationRaw: POINT { x: 0, y: 0 },
        dwTime: 0,
        historyCount: 0,
        InputData: 0,
        dwKeyStates: 0,
        PerformanceCount: 0,
        ButtonChangeType: 0,
    }
}

fn build_touch_contact(pointer_id: u32, pt: Point2i, flags: POINTER_FLAGS) -> POINTER_TYPE_INFO {
    let mut pointer_info = empty_pointer_info(PT_TOUCH, pointer_id, flags);
    pointer_info.ptPixelLocation = POINT { x: pt.x, y: pt.y };

    let touch_info = POINTER_TOUCH_INFO {
        pointerInfo: pointer_info,
        touchFlags: TOUCH_FLAG_NONE,
        touchMask: TOUCH_MASK_CONTACTAREA,
        rcContact: RECT {
            left: pt.x - CONTACT_HALF_SIZE_PX,
            top: pt.y - CONTACT_HALF_SIZE_PX,
            right: pt.x + CONTACT_HALF_SIZE_PX,
            bottom: pt.y + CONTACT_HALF_SIZE_PX,
        },
        rcContactRaw: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        orientation: 0,
        pressure: 0,
    };

    POINTER_TYPE_INFO {
        r#type: PT_TOUCH,
        Anonymous: POINTER_TYPE_INFO_0 {
            touchInfo: touch_info,
        },
    }
}

fn build_touchpad_contact(
    pointer_id: u32,
    pt_himetric: Point2i,
    flags: POINTER_FLAGS,
) -> POINTER_TYPE_INFO {
    let mut pointer_info = empty_pointer_info(PT_TOUCHPAD, pointer_id, flags);
    pointer_info.ptHimetricLocation = POINT {
        x: pt_himetric.x,
        y: pt_himetric.y,
    };

    let touch_info = POINTER_TOUCH_INFO {
        pointerInfo: pointer_info,
        touchFlags: TOUCH_FLAG_NONE,
        touchMask: 0,
        rcContact: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        rcContactRaw: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        orientation: 0,
        pressure: 0,
    };

    POINTER_TYPE_INFO {
        r#type: PT_TOUCHPAD,
        Anonymous: POINTER_TYPE_INFO_0 {
            touchInfo: touch_info,
        },
    }
}

fn resolve_create_synthetic_pointer_device2() -> Option<CreateSyntheticPointerDevice2Fn> {
    // "user32.dll\0" en UTF-16.
    const USER32_UTF16: [u16; 11] = [
        b'u' as u16,
        b's' as u16,
        b'e' as u16,
        b'r' as u16,
        b'3' as u16,
        b'2' as u16,
        b'.' as u16,
        b'd' as u16,
        b'l' as u16,
        b'l' as u16,
        0,
    ];
    const PROC_NAME: &[u8] = b"CreateSyntheticPointerDevice2\0";

    // SAFETY: `user32.dll` ya está cargada en el proceso (enlazada por `windows-sys`) y la
    // cadena está terminada en nulo.
    let module = unsafe { GetModuleHandleW(USER32_UTF16.as_ptr()) };
    if module.is_null() {
        return None;
    }

    // SAFETY: `module` es un HMODULE válido y `PROC_NAME` es una cadena C terminada en nulo.
    let symbol = unsafe { GetProcAddress(module, PROC_NAME.as_ptr()) }?;

    // SAFETY: `CreateSyntheticPointerDevice2` en `user32.dll` usa convención `"system"` y
    // acepta `*const SyntheticDeviceCreationParams` devolviendo `HSYNTHETICPOINTERDEVICE`.
    let func: CreateSyntheticPointerDevice2Fn = unsafe { std::mem::transmute(symbol) };
    Some(func)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_creation_params_abi_layout() {
        // En x86_64 y ARM64:
        // pointer_type(4) + max_count(4) + feedback_mode(4) + pad(4) + h_monitor(8)
        // + device_width(4) + device_height(4) + options(4) + pad(4) = 40 bytes.
        #[cfg(target_pointer_width = "64")]
        assert_eq!(size_of::<SyntheticDeviceCreationParams>(), 40);
        assert_eq!(
            align_of::<SyntheticDeviceCreationParams>(),
            align_of::<HMONITOR>()
        );
    }

    #[test]
    fn touch_injector_raii_lifecycle() {
        let injector =
            TouchInjector::new().expect("CreateSyntheticPointerDevice(PT_TOUCH) debe inicializar");
        assert!(!injector.is_active());
        assert_eq!(injector.backend(), PinchBackend::Touch);
        drop(injector);
    }

    #[test]
    fn touchpad_injector_raii_lifecycle_if_available() {
        const ERROR_NOT_SUPPORTED: u32 = 50;
        if TouchpadInjector::is_available() {
            match TouchpadInjector::new() {
                Ok(injector) => {
                    assert!(!injector.is_active());
                    assert_eq!(injector.backend(), PinchBackend::Touchpad);
                    drop(injector);
                }
                // Windows Server 2025 exporta el símbolo pero devuelve ERROR_NOT_SUPPORTED (50);
                // en producción `ActiveInjector::new_for_setting` cae automáticamente a `PT_TOUCH`.
                Err(err) if err.code == ERROR_NOT_SUPPORTED => {}
                Err(err) => panic!(
                    "Error inesperado al crear CreateSyntheticPointerDevice2(PT_TOUCHPAD): {err}"
                ),
            }
        }
    }
}
