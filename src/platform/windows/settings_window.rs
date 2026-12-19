use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, COLOR_BTNFACE, CreateFontW, DeleteObject, FW_NORMAL, HBRUSH, HFONT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON,
    BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CreateWindowExW,
    DefWindowProcW, DestroyWindow, ES_AUTOHSCROLL, GWLP_USERDATA, GetDlgItem, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, HMENU, ICON_BIG, ICON_SMALL, IDCANCEL, IDOK, IsWindow,
    MB_ICONWARNING, MB_OK, MessageBoxW, PostMessageW, RegisterClassExW, SW_RESTORE, SW_SHOW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_NCDESTROY, WM_SETFONT, WM_SETICON, WNDCLASSEXW, WS_CAPTION, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use super::autostart;
use super::dpi;
use super::paths;
use super::tray::OwnedIcon;
use crate::core::config::{BackendSetting, Config, LanguageSetting, ParsedHotkey, TriggerKind};
use crate::core::filter::AppFilter;
use crate::core::i18n::{Lang, Strings};

/// Mensaje enviado al `TrayHost` cuando el usuario guarda cambios desde la ventana de ajustes.
pub const WM_APP_SETTINGS_SAVED: u32 = WM_APP + 2;

const ICO_APP: &[u8] = include_bytes!("../../../assets/icons/app.ico");

const SETTINGS_CLASS_UTF16: &[u16] = &[
    b'D' as u16,
    b'u' as u16,
    b'a' as u16,
    b'l' as u16,
    b'Z' as u16,
    b'o' as u16,
    b'o' as u16,
    b'm' as u16,
    b'S' as u16,
    b'e' as u16,
    b't' as u16,
    b't' as u16,
    b'i' as u16,
    b'n' as u16,
    b'g' as u16,
    b's' as u16,
    b'W' as u16,
    b'n' as u16,
    b'd' as u16,
    0,
];

const IDC_TRIGGER: i32 = 201;
const IDC_BACKEND: i32 = 202;
const IDC_SENSITIVITY: i32 = 203;
const IDC_SMOOTHING: i32 = 204;
const IDC_TIMEOUT: i32 = 205;
const IDC_INVERT: i32 = 206;
const IDC_PAUSE_HOTKEY: i32 = 207;
const IDC_EXCLUDED_APPS: i32 = 208;
const IDC_LANGUAGE: i32 = 209;
const IDC_AUTOSTART: i32 = 210;
const IDC_BTN_RESET: i32 = 211;

const SS_CENTERIMAGE: u32 = 0x0200;

static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
static ACTIVE_SETTINGS_HWND: AtomicIsize = AtomicIsize::new(0);

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Wrapper RAII para `HFONT`.
struct OwnedFont(HFONT);

impl Drop for OwnedFont {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` fue creado con `CreateFontW` y solo se libera una vez.
            unsafe {
                DeleteObject(self.0 as *mut c_void);
            }
            self.0 = ptr::null_mut();
        }
    }
}

struct SettingsWndState {
    owner_hwnd: HWND,
    base_config: Config,
    lang: Lang,
    _font: OwnedFont,
    _icon_small: Option<OwnedIcon>,
    _icon_big: Option<OwnedIcon>,
}

/// Devuelve el `HWND` de la ventana de configuración si está abierta (para `IsDialogMessageW`).
#[inline]
pub fn active_hwnd() -> HWND {
    ACTIVE_SETTINGS_HWND.load(Ordering::Acquire) as HWND
}

/// Cierra la ventana de configuración si permanece abierta al salir de la aplicación.
pub fn close_if_open() {
    let hwnd = active_hwnd();
    if !hwnd.is_null() {
        // SAFETY: Comprueba validez de `hwnd` antes de destruirla en el hilo UI.
        unsafe {
            if IsWindow(hwnd) != 0 {
                DestroyWindow(hwnd);
            }
        }
    }
}

/// Abre la ventana nativa de configuración (o la trae al frente si ya está abierta).
pub fn open_or_focus(owner_hwnd: HWND, current: &Config, lang: Lang) {
    let existing = active_hwnd();
    if !existing.is_null() {
        // SAFETY: `existing` solo se escribe/destruye en el hilo UI.
        unsafe {
            if IsWindow(existing) != 0 {
                ShowWindow(existing, SW_RESTORE);
                SetForegroundWindow(existing);
                return;
            }
        }
        ACTIVE_SETTINGS_HWND.store(0, Ordering::Release);
    }

    // SAFETY: `GetModuleHandleW(null)` devuelve el módulo del ejecutable actual.
    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

    if !CLASS_REGISTERED.load(Ordering::Acquire) {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(settings_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: (COLOR_BTNFACE + 1) as HBRUSH,
            lpszMenuName: ptr::null(),
            lpszClassName: SETTINGS_CLASS_UTF16.as_ptr(),
            hIconSm: ptr::null_mut(),
        };
        // SAFETY: `wc` está inicializado y `SETTINGS_CLASS_UTF16` es estática terminada en nulo.
        if unsafe { RegisterClassExW(&wc) } != 0 {
            CLASS_REGISTERED.store(true, Ordering::Release);
        }
    }

    let cursor = dpi::cursor_position().unwrap_or_default();
    let metrics = dpi::monitor_metrics_at(cursor).ok();
    let dpi_x = metrics.map_or(96, |m| m.dpi_x);
    let scale = dpi_x as f32 / 96.0;
    let s = |v: i32| -> i32 { (v as f32 * scale).round() as i32 };

    let client_w = s(460);
    let client_h = s(396);
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;

    let mut wr = RECT {
        left: 0,
        top: 0,
        right: client_w,
        bottom: client_h,
    };
    // SAFETY: Ajusta el rectángulo para incluir barra de título y bordes estándar.
    unsafe {
        AdjustWindowRectEx(&mut wr, style, 0, 0);
    }
    let win_w = wr.right - wr.left;
    let win_h = wr.bottom - wr.top;

    let (pos_x, pos_y) = if let Some(m) = metrics {
        let cx = m.work_rect.left + (m.work_rect.width() - win_w) / 2;
        let cy = m.work_rect.top + (m.work_rect.height() - win_h) / 2;
        (cx, cy)
    } else {
        (160, 160)
    };

    let strings = Strings::for_lang(lang);
    let title_w = to_wide_nul(strings.settings_title);

    // SAFETY: Crea una ventana top-level nativa sin dependencias externas.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            SETTINGS_CLASS_UTF16.as_ptr(),
            title_w.as_ptr(),
            style,
            pos_x,
            pos_y,
            win_w,
            win_h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return;
    }

    let font_height = -((9.0 * dpi_x as f32 / 72.0).round() as i32);
    let font_face = to_wide_nul("Segoe UI");
    // SAFETY: Crea fuente ClearType escalada al DPI del monitor actual.
    let hfont = unsafe {
        CreateFontW(
            font_height,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0, // OUT_DEFAULT_PRECIS
            0, // CLIP_DEFAULT_PRECIS
            CLEARTYPE_QUALITY as u32,
            0, // DEFAULT_PITCH | FF_DONTCARE
            font_face.as_ptr(),
        )
    };

    let icon_small = OwnedIcon::from_ico_bytes(ICO_APP, s(16).clamp(16, 48));
    let icon_big = OwnedIcon::from_ico_bytes(ICO_APP, s(32).clamp(24, 64));
    if let Some(ref ic) = icon_small {
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, ic.raw() as LPARAM);
        }
    }
    if let Some(ref ic) = icon_big {
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, ic.raw() as LPARAM);
        }
    }

    build_controls(hwnd, hinstance, hfont, strings, scale);

    let mut initial_cfg = current.clone();
    initial_cfg.autostart = autostart::is_enabled();
    populate_controls(hwnd, &initial_cfg);

    let state = Box::new(SettingsWndState {
        owner_hwnd,
        base_config: initial_cfg,
        lang,
        _font: OwnedFont(hfont),
        _icon_small: icon_small,
        _icon_big: icon_big,
    });
    let state_ptr = Box::into_raw(state) as isize;
    // SAFETY: `state_ptr` se libera exactamente una vez en `WM_NCDESTROY`.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);
    }
    ACTIVE_SETTINGS_HWND.store(hwnd as isize, Ordering::Release);

    // SAFETY: Muestra la ventana y la trae al foco del usuario.
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

fn build_controls(
    hwnd: HWND,
    hinstance: *mut c_void,
    hfont: HFONT,
    strings: &'static Strings,
    scale: f32,
) {
    let s = |v: i32| -> i32 { (v as f32 * scale).round() as i32 };
    let margin = s(16);
    let label_w = s(200);
    let field_x = margin + label_w + s(8);
    let field_w = s(460) - field_x - margin;
    let row_h = s(24);
    let step_y = s(32);

    let mut y = margin;

    // 1. Disparador
    create_label(hwnd, hinstance, hfont, strings.settings_trigger, margin, y, label_w, row_h);
    let cb_trigger = create_combobox(hwnd, hinstance, hfont, IDC_TRIGGER, field_x, y, field_w, s(180));
    for item in [
        strings.settings_trigger_alt,
        strings.settings_trigger_xbutton1,
        strings.settings_trigger_xbutton2,
        strings.settings_trigger_rmb,
        strings.settings_trigger_ctrl_shift,
    ] {
        combo_add_string(cb_trigger, item);
    }
    y += step_y;

    // 2. Backend
    create_label(hwnd, hinstance, hfont, strings.settings_backend, margin, y, label_w, row_h);
    let cb_backend = create_combobox(hwnd, hinstance, hfont, IDC_BACKEND, field_x, y, field_w, s(140));
    for item in [
        strings.settings_backend_auto,
        strings.settings_backend_touchpad,
        strings.settings_backend_touch,
    ] {
        combo_add_string(cb_backend, item);
    }
    y += step_y;

    // 3. Sensibilidad
    create_label(hwnd, hinstance, hfont, strings.settings_sensitivity, margin, y, label_w, row_h);
    create_edit(hwnd, hinstance, hfont, IDC_SENSITIVITY, field_x, y, s(100), row_h);
    y += step_y;

    // 4. Suavizado
    create_label(hwnd, hinstance, hfont, strings.settings_smoothing, margin, y, label_w, row_h);
    create_edit(hwnd, hinstance, hfont, IDC_SMOOTHING, field_x, y, s(100), row_h);
    y += step_y;

    // 5. Tiempo de liberación
    create_label(hwnd, hinstance, hfont, strings.settings_timeout, margin, y, label_w, row_h);
    create_edit(hwnd, hinstance, hfont, IDC_TIMEOUT, field_x, y, s(100), row_h);
    y += step_y;

    // 6. Invertir zoom
    create_checkbox(
        hwnd,
        hinstance,
        hfont,
        IDC_INVERT,
        strings.settings_invert_zoom,
        field_x,
        y,
        field_w,
        row_h,
    );
    y += step_y;

    // 7. Atajo de pausa
    create_label(hwnd, hinstance, hfont, strings.settings_pause_hotkey, margin, y, label_w, row_h);
    create_edit(hwnd, hinstance, hfont, IDC_PAUSE_HOTKEY, field_x, y, field_w, row_h);
    y += step_y;

    // 8. Apps excluidas
    create_label(hwnd, hinstance, hfont, strings.settings_excluded_apps, margin, y, label_w, row_h);
    create_edit(hwnd, hinstance, hfont, IDC_EXCLUDED_APPS, field_x, y, field_w, row_h);
    y += step_y;

    // 9. Idioma
    create_label(hwnd, hinstance, hfont, strings.settings_language, margin, y, label_w, row_h);
    let cb_lang = create_combobox(hwnd, hinstance, hfont, IDC_LANGUAGE, field_x, y, field_w, s(140));
    for item in [strings.settings_language_auto, "Español (es)", "English (en)"] {
        combo_add_string(cb_lang, item);
    }
    y += step_y;

    // 10. Autoinicio
    create_checkbox(
        hwnd,
        hinstance,
        hfont,
        IDC_AUTOSTART,
        strings.settings_autostart,
        field_x,
        y,
        field_w,
        row_h,
    );
    y += step_y + s(12);

    // Barra inferior de botones
    let btn_h = s(28);
    let reset_w = s(112);
    let action_w = s(92);
    let gap = s(8);
    let right_edge = s(460) - margin;

    create_button(
        hwnd,
        hinstance,
        hfont,
        IDC_BTN_RESET,
        strings.settings_reset,
        margin,
        y,
        reset_w,
        btn_h,
        false,
    );
    create_button(
        hwnd,
        hinstance,
        hfont,
        IDOK,
        strings.settings_save,
        right_edge - action_w * 2 - gap,
        y,
        action_w,
        btn_h,
        true,
    );
    create_button(
        hwnd,
        hinstance,
        hfont,
        IDCANCEL,
        strings.settings_cancel,
        right_edge - action_w,
        y,
        action_w,
        btn_h,
        false,
    );
}

fn populate_controls(hwnd: HWND, cfg: &Config) {
    let trigger_idx = match cfg.trigger {
        TriggerKind::Alt => 0,
        TriggerKind::XButton1 => 1,
        TriggerKind::XButton2 => 2,
        TriggerKind::Rmb => 3,
        TriggerKind::CtrlShift => 4,
    };
    combo_set_sel(hwnd, IDC_TRIGGER, trigger_idx);

    let backend_idx = match cfg.backend {
        BackendSetting::Auto => 0,
        BackendSetting::Touchpad => 1,
        BackendSetting::Touch => 2,
    };
    combo_set_sel(hwnd, IDC_BACKEND, backend_idx);

    set_control_text(hwnd, IDC_SENSITIVITY, &format!("{:.2}", cfg.sensitivity));
    set_control_text(hwnd, IDC_SMOOTHING, &cfg.smoothing_ms.to_string());
    set_control_text(hwnd, IDC_TIMEOUT, &cfg.gesture_timeout_ms.to_string());
    set_checkbox(hwnd, IDC_INVERT, cfg.invert_zoom);
    set_control_text(hwnd, IDC_PAUSE_HOTKEY, &cfg.pause_hotkey);
    set_control_text(hwnd, IDC_EXCLUDED_APPS, &cfg.excluded_apps.to_list_string());

    let lang_idx = match cfg.language {
        LanguageSetting::Auto => 0,
        LanguageSetting::Es => 1,
        LanguageSetting::En => 2,
    };
    combo_set_sel(hwnd, IDC_LANGUAGE, lang_idx);
    set_checkbox(hwnd, IDC_AUTOSTART, cfg.autostart);
}

fn handle_save(hwnd: HWND, state: &SettingsWndState) {
    let strings = Strings::for_lang(state.lang);

    let sens_raw = get_control_text(hwnd, IDC_SENSITIVITY).replace(',', ".");
    let smooth_raw = get_control_text(hwnd, IDC_SMOOTHING);
    let timeout_raw = get_control_text(hwnd, IDC_TIMEOUT);

    let Ok(sens) = sens_raw.trim().parse::<f32>() else {
        show_warning(hwnd, strings.settings_validation_title, strings.settings_invalid_number);
        return;
    };
    let Ok(smoothing_ms) = smooth_raw.trim().parse::<u32>() else {
        show_warning(hwnd, strings.settings_validation_title, strings.settings_invalid_number);
        return;
    };
    let Ok(timeout_ms) = timeout_raw.trim().parse::<u64>() else {
        show_warning(hwnd, strings.settings_validation_title, strings.settings_invalid_number);
        return;
    };
    if !sens.is_finite() {
        show_warning(hwnd, strings.settings_validation_title, strings.settings_invalid_number);
        return;
    }

    let pause_hotkey = get_control_text(hwnd, IDC_PAUSE_HOTKEY).trim().to_string();
    if ParsedHotkey::parse(&pause_hotkey).is_err() {
        show_warning(hwnd, strings.settings_validation_title, strings.settings_invalid_hotkey);
        return;
    }

    let trigger = match combo_get_sel(hwnd, IDC_TRIGGER) {
        1 => TriggerKind::XButton1,
        2 => TriggerKind::XButton2,
        3 => TriggerKind::Rmb,
        4 => TriggerKind::CtrlShift,
        _ => TriggerKind::Alt,
    };

    let backend = match combo_get_sel(hwnd, IDC_BACKEND) {
        1 => BackendSetting::Touchpad,
        2 => BackendSetting::Touch,
        _ => BackendSetting::Auto,
    };

    let language = match combo_get_sel(hwnd, IDC_LANGUAGE) {
        1 => LanguageSetting::Es,
        2 => LanguageSetting::En,
        _ => LanguageSetting::Auto,
    };

    let excluded_raw = get_control_text(hwnd, IDC_EXCLUDED_APPS);
    let invert_zoom = get_checkbox(hwnd, IDC_INVERT);
    let autostart_enabled = get_checkbox(hwnd, IDC_AUTOSTART);

    let updated = Config {
        language,
        autostart: autostart_enabled,
        pause_hotkey,
        trigger,
        backend,
        sensitivity: sens.clamp(0.1, 5.0),
        smoothing_ms: smoothing_ms.min(500),
        gesture_timeout_ms: timeout_ms.clamp(50, 2000),
        invert_zoom,
        excluded_apps: AppFilter::from_list_str(&excluded_raw),
        fallback_apps: state.base_config.fallback_apps.clone(),
        check_updates: state.base_config.check_updates,
    };

    if let Err(err) = paths::save_config(&updated) {
        show_warning(hwnd, strings.settings_validation_title, &err);
        return;
    }

    let _ = autostart::set_enabled(autostart_enabled);

    if !state.owner_hwnd.is_null() {
        // SAFETY: Notifica al `TrayHost` para aplicar la recarga en caliente de inmediato.
        unsafe {
            PostMessageW(state.owner_hwnd, WM_APP_SETTINGS_SAVED, 0, 0);
        }
    }

    // SAFETY: Cierra limpiamente la ventana tras guardar.
    unsafe {
        DestroyWindow(hwnd);
    }
}

fn show_warning(hwnd: HWND, title: &str, text: &str) {
    let title_w = to_wide_nul(title);
    let text_w = to_wide_nul(text);
    // SAFETY: `title_w` y `text_w` están terminadas en nulo.
    unsafe {
        MessageBoxW(hwnd, text_w.as_ptr(), title_w.as_ptr(), MB_OK | MB_ICONWARNING);
    }
}

fn create_label(
    parent: HWND,
    hinstance: *mut c_void,
    hfont: HFONT,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    let cls = to_wide_nul("STATIC");
    let txt = to_wide_nul(text);
    // SAFETY: Crea control hijo estándar `STATIC`.
    let ctrl = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | SS_CENTERIMAGE,
            x,
            y,
            w,
            h,
            parent,
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    apply_font(ctrl, hfont);
}

fn create_edit(
    parent: HWND,
    hinstance: *mut c_void,
    hfont: HFONT,
    id: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> HWND {
    let cls = to_wide_nul("EDIT");
    let empty = [0u16];
    // SAFETY: Crea control hijo estándar `EDIT` con borde cliente.
    let ctrl = unsafe {
        CreateWindowExW(
            WS_EX_CLIENTEDGE,
            cls.as_ptr(),
            empty.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | (ES_AUTOHSCROLL as u32),
            x,
            y,
            w,
            h,
            parent,
            id as usize as HMENU,
            hinstance,
            ptr::null(),
        )
    };
    apply_font(ctrl, hfont);
    ctrl
}

fn create_combobox(
    parent: HWND,
    hinstance: *mut c_void,
    hfont: HFONT,
    id: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> HWND {
    let cls = to_wide_nul("COMBOBOX");
    let empty = [0u16];
    // SAFETY: Crea control hijo estándar `COMBOBOX` desplegable de solo selección.
    let ctrl = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            empty.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | (CBS_DROPDOWNLIST as u32),
            x,
            y,
            w,
            h,
            parent,
            id as usize as HMENU,
            hinstance,
            ptr::null(),
        )
    };
    apply_font(ctrl, hfont);
    ctrl
}

fn create_checkbox(
    parent: HWND,
    hinstance: *mut c_void,
    hfont: HFONT,
    id: i32,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> HWND {
    let cls = to_wide_nul("BUTTON");
    let txt = to_wide_nul(text);
    // SAFETY: Crea control hijo estándar `BUTTON` (`BS_AUTOCHECKBOX`).
    let ctrl = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | (BS_AUTOCHECKBOX as u32),
            x,
            y,
            w,
            h,
            parent,
            id as usize as HMENU,
            hinstance,
            ptr::null(),
        )
    };
    apply_font(ctrl, hfont);
    ctrl
}

#[allow(clippy::too_many_arguments)]
fn create_button(
    parent: HWND,
    hinstance: *mut c_void,
    hfont: HFONT,
    id: i32,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    is_default: bool,
) -> HWND {
    let cls = to_wide_nul("BUTTON");
    let txt = to_wide_nul(text);
    let kind = if is_default {
        BS_DEFPUSHBUTTON as u32
    } else {
        BS_PUSHBUTTON as u32
    };
    // SAFETY: Crea control hijo estándar `BUTTON`.
    let ctrl = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | kind,
            x,
            y,
            w,
            h,
            parent,
            id as usize as HMENU,
            hinstance,
            ptr::null(),
        )
    };
    apply_font(ctrl, hfont);
    ctrl
}

fn apply_font(ctrl: HWND, hfont: HFONT) {
    if !ctrl.is_null() && !hfont.is_null() {
        // SAFETY: `ctrl` y `hfont` son válidos durante la vida de la ventana de ajustes.
        unsafe {
            SendMessageW(ctrl, WM_SETFONT, hfont as WPARAM, 1);
        }
    }
}

fn combo_add_string(combo: HWND, text: &str) {
    if combo.is_null() {
        return;
    }
    let wide = to_wide_nul(text);
    // SAFETY: `CB_ADDSTRING` copia internamente la cadena UTF-16 terminada en nulo.
    unsafe {
        SendMessageW(combo, CB_ADDSTRING, 0, wide.as_ptr() as LPARAM);
    }
}

fn combo_set_sel(parent: HWND, id: i32, idx: usize) {
    // SAFETY: `GetDlgItem` devuelve el HWND del hijo o nulo.
    let ctrl = unsafe { GetDlgItem(parent, id) };
    if !ctrl.is_null() {
        unsafe {
            SendMessageW(ctrl, CB_SETCURSEL, idx, 0);
        }
    }
}

fn combo_get_sel(parent: HWND, id: i32) -> isize {
    let ctrl = unsafe { GetDlgItem(parent, id) };
    if ctrl.is_null() {
        return 0;
    }
    // SAFETY: `CB_GETCURSEL` devuelve el índice seleccionado o `-1`.
    unsafe { SendMessageW(ctrl, CB_GETCURSEL, 0, 0) }
}

fn set_control_text(parent: HWND, id: i32, text: &str) {
    let ctrl = unsafe { GetDlgItem(parent, id) };
    if !ctrl.is_null() {
        let wide = to_wide_nul(text);
        // SAFETY: `ctrl` es válido y `wide` está terminada en nulo.
        unsafe {
            SetWindowTextW(ctrl, wide.as_ptr());
        }
    }
}

fn get_control_text(parent: HWND, id: i32) -> String {
    let ctrl = unsafe { GetDlgItem(parent, id) };
    if ctrl.is_null() {
        return String::new();
    }
    // SAFETY: Consulta longitud exacta antes de leer a buffer UTF-16.
    let len = unsafe { GetWindowTextLengthW(ctrl) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(ctrl, buf.as_mut_ptr(), buf.len() as i32) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
}

fn set_checkbox(parent: HWND, id: i32, checked: bool) {
    let ctrl = unsafe { GetDlgItem(parent, id) };
    if !ctrl.is_null() {
        let state = if checked { BST_CHECKED } else { BST_UNCHECKED };
        unsafe {
            SendMessageW(ctrl, BM_SETCHECK, state as WPARAM, 0);
        }
    }
}

fn get_checkbox(parent: HWND, id: i32) -> bool {
    let ctrl = unsafe { GetDlgItem(parent, id) };
    if ctrl.is_null() {
        return false;
    }
    // SAFETY: `BM_GETCHECK` devuelve `BST_CHECKED` si está marcado.
    unsafe { SendMessageW(ctrl, BM_GETCHECK, 0, 0) as u32 == BST_CHECKED }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let cmd_id = (w_param & 0xFFFF) as i32;
            match cmd_id {
                IDOK => {
                    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) }
                        as *mut SettingsWndState;
                    if !ptr.is_null() {
                        // SAFETY: `ptr` es válido mientras no haya llegado `WM_NCDESTROY`.
                        let state = unsafe { &*ptr };
                        handle_save(hwnd, state);
                    }
                    return 0;
                }
                IDCANCEL => {
                    // SAFETY: Cierra la ventana sin guardar cambios.
                    unsafe {
                        DestroyWindow(hwnd);
                    }
                    return 0;
                }
                IDC_BTN_RESET => {
                    populate_controls(hwnd, &Config::default());
                    return 0;
                }
                _ => {}
            }
        }
        WM_CLOSE => {
            unsafe {
                DestroyWindow(hwnd);
            }
            return 0;
        }
        WM_NCDESTROY => {
            ACTIVE_SETTINGS_HWND.store(0, Ordering::Release);
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) }
                as *mut SettingsWndState;
            if !ptr.is_null() {
                // SAFETY: Recupera propiedad del `Box` asignado en `open_or_focus` para liberar
                // `HFONT`, `HICON` y memoria asociada exactamente una vez.
                unsafe {
                    drop(Box::from_raw(ptr));
                }
            }
            return 0;
        }
        _ => {}
    }

    // SAFETY: Delegación estándar a `DefWindowProcW`.
    unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) }
}
