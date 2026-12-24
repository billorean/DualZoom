use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, COLOR_BTNFACE, CreateFontW, DeleteObject, FW_NORMAL, HBRUSH, HFONT,
    InvalidateRect,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED};
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetFocus, SetFocus, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING,
    CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CreateWindowExW, DefWindowProcW, DestroyWindow,
    ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_LEFT, ES_MULTILINE, GWLP_USERDATA, GetDlgCtrlID, GetDlgItem,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HMENU, ICON_BIG, ICON_SMALL,
    IDC_ARROW, IDCANCEL, IDOK, IsDialogMessageW, IsWindow, LoadCursorW, MB_ICONWARNING, MB_OK, MSG,
    MessageBoxW, MoveWindow, RegisterClassExW, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    WM_APP, WM_CLOSE, WM_COMMAND, WM_DPICHANGED, WM_KEYDOWN, WM_NCDESTROY, WM_SETFONT, WM_SETICON,
    WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use super::dpi;
use super::locale;
use super::paths;
use super::tray::OwnedIcon;
use crate::core::config::{BackendSetting, Config, LanguageSetting, ParsedHotkey, TriggerKind};
use crate::core::filter::AppFilter;
use crate::core::i18n::{Lang, Strings};
use crate::platform::Rect2i;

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
const IDC_SHOW_OSD: i32 = 212;

const SS_CENTERIMAGE: u32 = 0x0200;
const BN_CLICKED: usize = 0;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETRECT: u32 = 0x00B3;
const VK_A: WPARAM = 0x41;
const LOGICAL_CLIENT_W: i32 = 500;
const LOGICAL_CLIENT_H: i32 = 506;
const SETTINGS_WND_STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;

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
                DeleteObject(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn create_ui_font(dpi_x: u32) -> OwnedFont {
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
    OwnedFont(hfont)
}

struct SettingsWndState {
    owner_hwnd: HWND,
    base_config: Config,
    lang: Lang,
    controls: Vec<(HWND, Rect2i)>,
    _font: OwnedFont,
    _icon_small: Option<OwnedIcon>,
    _icon_big: Option<OwnedIcon>,
}

struct SaveContext {
    owner_hwnd: HWND,
    lang: Lang,
    fallback_apps: AppFilter,
    check_updates: bool,
}

/// Devuelve el `HWND` de la ventana de configuración si está abierta.
#[inline]
pub fn active_hwnd() -> HWND {
    ACTIVE_SETTINGS_HWND.load(Ordering::Acquire) as HWND
}

/// Despacha mensajes de diálogo (`Tab`, `Enter`, `Esc`) y soporte `Ctrl+A` para controles `EDIT`.
pub fn handle_dialog_message(msg: &MSG) -> bool {
    let dlg_hwnd = active_hwnd();
    if dlg_hwnd.is_null() {
        return false;
    }

    if msg.message == WM_KEYDOWN && msg.wParam == VK_A {
        // SAFETY: Consulta de estado de modificadores sin precondiciones de memoria.
        let ctrl_down = unsafe { (GetAsyncKeyState(VK_CONTROL as i32) as u16) & 0x8000 != 0 };
        let alt_down = unsafe { (GetAsyncKeyState(VK_MENU as i32) as u16) & 0x8000 != 0 };
        let shift_down = unsafe { (GetAsyncKeyState(VK_SHIFT as i32) as u16) & 0x8000 != 0 };
        if ctrl_down && !alt_down && !shift_down {
            // SAFETY: `GetFocus` devuelve el control hijo activo o nulo.
            let focused = unsafe { GetFocus() };
            if !focused.is_null() {
                let id = unsafe { GetDlgCtrlID(focused) };
                if matches!(
                    id,
                    IDC_SENSITIVITY
                        | IDC_SMOOTHING
                        | IDC_TIMEOUT
                        | IDC_PAUSE_HOTKEY
                        | IDC_EXCLUDED_APPS
                ) {
                    // SAFETY: `focused` es un control `EDIT` válido de esta ventana.
                    unsafe {
                        SendMessageW(focused, EM_SETSEL, 0, -1);
                    }
                    return true;
                }
            }
        }
    }

    // SAFETY: Permite navegación nativa con Tab, Enter y Esc cuando la ventana está abierta.
    unsafe { IsDialogMessageW(dlg_hwnd, msg) != 0 }
}

/// Sincroniza el checkbox de autoinicio si el usuario lo cambia desde la bandeja mientras
/// la ventana de configuración está abierta.
pub fn sync_external_autostart(enabled: bool) {
    let hwnd = active_hwnd();
    if !hwnd.is_null() {
        // SAFETY: Comprueba validez de `hwnd` en el mismo hilo UI.
        unsafe {
            if IsWindow(hwnd) != 0 {
                set_checkbox(hwnd, IDC_AUTOSTART, enabled);
            }
        }
    }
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
        // SAFETY: `IDC_ARROW` es un recurso de cursor estándar del sistema.
        let cursor = unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(settings_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: cursor,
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

    let client_w = s(LOGICAL_CLIENT_W);
    let client_h = s(LOGICAL_CLIENT_H);
    let mut wr = RECT {
        left: 0,
        top: 0,
        right: client_w,
        bottom: client_h,
    };
    // SAFETY: Ajusta el rectángulo para incluir barra de título y bordes escalados al DPI real.
    unsafe {
        AdjustWindowRectExForDpi(&mut wr, SETTINGS_WND_STYLE, 0, 0, dpi_x);
    }
    let win_w = wr.right - wr.left;
    let win_h = wr.bottom - wr.top;

    let (pos_x, pos_y) = if let Some(m) = metrics {
        let cx = m.work_rect.left + (m.work_rect.width() - win_w) / 2;
        let cy = m.work_rect.top + (m.work_rect.height() - win_h) / 2;
        (cx.max(m.work_rect.left), cy.max(m.work_rect.top))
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
            SETTINGS_WND_STYLE,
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

    let font = create_ui_font(dpi_x);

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

    let controls = build_controls(hwnd, hinstance, font.0, strings, scale);

    let mut initial_cfg = current.clone();
    initial_cfg.autostart =
        super::autostart::is_enabled_for_mode(paths::config_mode().is_portable());
    populate_controls(hwnd, &initial_cfg);

    let state = Box::new(SettingsWndState {
        owner_hwnd,
        base_config: initial_cfg,
        lang,
        controls,
        _font: font,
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
) -> Vec<(HWND, Rect2i)> {
    let s = |v: i32| -> i32 { (v as f32 * scale).round() as i32 };
    let mut layout = Vec::with_capacity(26);
    let mut record = |ctrl: HWND, x: i32, y: i32, w: i32, h: i32| {
        if !ctrl.is_null() {
            layout.push((ctrl, Rect2i::new(x, y, x + w, y + h)));
        }
    };

    let margin = 16;
    let label_w = 224;
    let field_x = margin + label_w + 8;
    let field_w = LOGICAL_CLIENT_W - field_x - margin;
    let full_w = LOGICAL_CLIENT_W - margin * 2;
    let row_h = 24;
    let step_y = 32;

    let mut y = margin;

    // 1. Disparador
    let lbl = create_label(
        hwnd,
        hinstance,
        hfont,
        strings.settings_trigger,
        s(margin),
        s(y),
        s(label_w),
        s(row_h),
    );
    record(lbl, margin, y, label_w, row_h);
    let cb_trigger = create_combobox(
        hwnd,
        hinstance,
        hfont,
        IDC_TRIGGER,
        s(field_x),
        s(y),
        s(field_w),
        s(180),
    );
    record(cb_trigger, field_x, y, field_w, 180);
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
    let lbl = create_label(
        hwnd,
        hinstance,
        hfont,
        strings.settings_backend,
        s(margin),
        s(y),
        s(label_w),
        s(row_h),
    );
    record(lbl, margin, y, label_w, row_h);
    let cb_backend = create_combobox(
        hwnd,
        hinstance,
        hfont,
        IDC_BACKEND,
        s(field_x),
        s(y),
        s(field_w),
        s(140),
    );
    record(cb_backend, field_x, y, field_w, 140);
    for item in [
        strings.settings_backend_auto,
        strings.settings_backend_touchpad,
        strings.settings_backend_touch,
    ] {
        combo_add_string(cb_backend, item);
    }
    y += step_y;

    // 3. Sensibilidad
    let lbl = create_label(
        hwnd,
        hinstance,
        hfont,
        strings.settings_sensitivity,
        s(margin),
        s(y),
        s(label_w),
        s(row_h),
    );
    record(lbl, margin, y, label_w, row_h);
    let ctrl = create_edit(
        hwnd,
        hinstance,
        hfont,
        IDC_SENSITIVITY,
        s(field_x),
        s(y),
        s(100),
        s(row_h),
    );
    record(ctrl, field_x, y, 100, row_h);
    y += step_y;

    // 4. Suavizado
    let lbl = create_label(
        hwnd,
        hinstance,
        hfont,
        strings.settings_smoothing,
        s(margin),
        s(y),
        s(label_w),
        s(row_h),
    );
    record(lbl, margin, y, label_w, row_h);
    let ctrl = create_edit(
        hwnd,
        hinstance,
        hfont,
        IDC_SMOOTHING,
        s(field_x),
        s(y),
        s(100),
        s(row_h),
    );
    record(ctrl, field_x, y, 100, row_h);
    y += step_y;

    // 5. Tiempo de liberación
    let lbl = create_label(
        hwnd,
        hinstance,
        hfont,
        strings.settings_timeout,
        s(margin),
        s(y),
        s(label_w),
        s(row_h),
    );
    record(lbl, margin, y, label_w, row_h);
    let ctrl = create_edit(
        hwnd,
        hinstance,
        hfont,
        IDC_TIMEOUT,
        s(field_x),
        s(y),
        s(100),
        s(row_h),
    );
    record(ctrl, field_x, y, 100, row_h);
    y += step_y;

    // 6. Invertir zoom
    let ctrl = create_checkbox(
        hwnd,
        hinstance,
        hfont,
        IDC_INVERT,
        strings.settings_invert_zoom,
        s(field_x),
        s(y),
        s(field_w),
        s(row_h),
    );
    record(ctrl, field_x, y, field_w, row_h);
    y += step_y;

    // 7. Atajo de pausa
    let lbl = create_label(
        hwnd,
        hinstance,
        hfont,
        strings.settings_pause_hotkey,
        s(margin),
        s(y),
        s(label_w),
        s(row_h),
    );
    record(lbl, margin, y, label_w, row_h);
    let ctrl = create_edit(
        hwnd,
        hinstance,
        hfont,
        IDC_PAUSE_HOTKEY,
        s(field_x),
        s(y),
        s(field_w),
        s(row_h),
    );
    record(ctrl, field_x, y, field_w, row_h);
    y += step_y;

    // 8. Indicador OSD al pausar/reanudar
    let ctrl = create_checkbox(
        hwnd,
        hinstance,
        hfont,
        IDC_SHOW_OSD,
        strings.settings_show_osd,
        s(field_x),
        s(y),
        s(field_w),
        s(row_h),
    );
    record(ctrl, field_x, y, field_w, row_h);
    y += step_y;

    // 9. Apps excluidas (etiqueta arriba + cuadro multilínea a ancho completo con word wrap)
    let excl_lbl_h = 20;
    let excl_edit_h = 80;
    let lbl = create_label_wrapped(
        hwnd,
        hinstance,
        hfont,
        strings.settings_excluded_apps,
        s(margin),
        s(y),
        s(full_w),
        s(excl_lbl_h),
    );
    record(lbl, margin, y, full_w, excl_lbl_h);
    y += excl_lbl_h + 2;
    let ctrl = create_multiline_edit(
        hwnd,
        hinstance,
        hfont,
        IDC_EXCLUDED_APPS,
        s(margin),
        s(y),
        s(full_w),
        s(excl_edit_h),
    );
    record(ctrl, margin, y, full_w, excl_edit_h);
    y += excl_edit_h + 12;

    // 9. Idioma
    let lbl = create_label(
        hwnd,
        hinstance,
        hfont,
        strings.settings_language,
        s(margin),
        s(y),
        s(label_w),
        s(row_h),
    );
    record(lbl, margin, y, label_w, row_h);
    let cb_lang = create_combobox(
        hwnd,
        hinstance,
        hfont,
        IDC_LANGUAGE,
        s(field_x),
        s(y),
        s(field_w),
        s(140),
    );
    record(cb_lang, field_x, y, field_w, 140);
    for item in [
        strings.settings_language_auto,
        "Español (es)",
        "English (en)",
    ] {
        combo_add_string(cb_lang, item);
    }
    y += step_y;

    // 10. Autoinicio
    let ctrl = create_checkbox(
        hwnd,
        hinstance,
        hfont,
        IDC_AUTOSTART,
        strings.settings_autostart,
        s(field_x),
        s(y),
        s(field_w),
        s(row_h),
    );
    record(ctrl, field_x, y, field_w, row_h);
    y += step_y + 12;

    // Barra inferior de botones
    let btn_h = 28;
    let reset_w = 112;
    let action_w = 92;
    let gap = 8;
    let right_edge = LOGICAL_CLIENT_W - margin;

    let ctrl = create_button(
        hwnd,
        hinstance,
        hfont,
        IDC_BTN_RESET,
        strings.settings_reset,
        s(margin),
        s(y),
        s(reset_w),
        s(btn_h),
        false,
    );
    record(ctrl, margin, y, reset_w, btn_h);
    let save_x = right_edge - action_w * 2 - gap;
    let ctrl = create_button(
        hwnd,
        hinstance,
        hfont,
        IDOK,
        strings.settings_save,
        s(save_x),
        s(y),
        s(action_w),
        s(btn_h),
        true,
    );
    record(ctrl, save_x, y, action_w, btn_h);
    let cancel_x = right_edge - action_w;
    let ctrl = create_button(
        hwnd,
        hinstance,
        hfont,
        IDCANCEL,
        strings.settings_cancel,
        s(cancel_x),
        s(y),
        s(action_w),
        s(btn_h),
        false,
    );
    record(ctrl, cancel_x, y, action_w, btn_h);

    layout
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
    set_checkbox(hwnd, IDC_SHOW_OSD, cfg.show_osd);
    set_control_text(hwnd, IDC_EXCLUDED_APPS, &cfg.excluded_apps.to_list_string());

    let lang_idx = match cfg.language {
        LanguageSetting::Auto => 0,
        LanguageSetting::Es => 1,
        LanguageSetting::En => 2,
    };
    combo_set_sel(hwnd, IDC_LANGUAGE, lang_idx);
    set_checkbox(hwnd, IDC_AUTOSTART, cfg.autostart);
}

fn focus_control(parent: HWND, id: i32) {
    // SAFETY: `GetDlgItem` devuelve el HWND del hijo o nulo.
    let ctrl = unsafe { GetDlgItem(parent, id) };
    if !ctrl.is_null() {
        // SAFETY: `ctrl` pertenece a la ventana de configuración activa.
        unsafe {
            SetFocus(ctrl);
        }
    }
}

fn handle_save(hwnd: HWND, ctx: SaveContext) {
    let strings = Strings::for_lang(ctx.lang);

    let sens_raw = get_control_text(hwnd, IDC_SENSITIVITY).replace(',', ".");
    let smooth_raw = get_control_text(hwnd, IDC_SMOOTHING);
    let timeout_raw = get_control_text(hwnd, IDC_TIMEOUT);

    let Ok(sens) = sens_raw.trim().parse::<f32>() else {
        show_warning(
            hwnd,
            strings.settings_validation_title,
            strings.settings_invalid_number,
        );
        focus_control(hwnd, IDC_SENSITIVITY);
        return;
    };
    if !sens.is_finite() || !(0.1..=5.0).contains(&sens) {
        show_warning(
            hwnd,
            strings.settings_validation_title,
            strings.settings_range_sensitivity,
        );
        focus_control(hwnd, IDC_SENSITIVITY);
        return;
    }

    let Ok(smoothing_ms) = smooth_raw.trim().parse::<u32>() else {
        show_warning(
            hwnd,
            strings.settings_validation_title,
            strings.settings_invalid_number,
        );
        focus_control(hwnd, IDC_SMOOTHING);
        return;
    };
    if smoothing_ms > 500 {
        show_warning(
            hwnd,
            strings.settings_validation_title,
            strings.settings_range_smoothing,
        );
        focus_control(hwnd, IDC_SMOOTHING);
        return;
    }

    let Ok(timeout_ms) = timeout_raw.trim().parse::<u64>() else {
        show_warning(
            hwnd,
            strings.settings_validation_title,
            strings.settings_invalid_number,
        );
        focus_control(hwnd, IDC_TIMEOUT);
        return;
    };
    if !(50..=2000).contains(&timeout_ms) {
        show_warning(
            hwnd,
            strings.settings_validation_title,
            strings.settings_range_timeout,
        );
        focus_control(hwnd, IDC_TIMEOUT);
        return;
    }

    let pause_hotkey = get_control_text(hwnd, IDC_PAUSE_HOTKEY).trim().to_string();
    if ParsedHotkey::parse(&pause_hotkey).is_err() {
        show_warning(
            hwnd,
            strings.settings_validation_title,
            strings.settings_invalid_hotkey,
        );
        focus_control(hwnd, IDC_PAUSE_HOTKEY);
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
    let show_osd = get_checkbox(hwnd, IDC_SHOW_OSD);
    let autostart_enabled = get_checkbox(hwnd, IDC_AUTOSTART);

    let updated = Config {
        language,
        autostart: autostart_enabled,
        pause_hotkey,
        show_osd,
        trigger,
        backend,
        sensitivity: sens,
        smoothing_ms,
        gesture_timeout_ms: timeout_ms,
        invert_zoom,
        excluded_apps: AppFilter::from_list_str(&excluded_raw),
        fallback_apps: ctx.fallback_apps,
        check_updates: ctx.check_updates,
    };

    if let Err(_err) = paths::save_config(&updated) {
        let msg = match paths::config_dir() {
            Ok(dir) => format!("{}\n\n{}", strings.settings_save_error, dir.display()),
            Err(_) => strings.settings_save_error.to_string(),
        };
        show_warning(hwnd, strings.settings_validation_title, &msg);
        return;
    }

    let mut hotkey_conflict = false;
    if !ctx.owner_hwnd.is_null() {
        // SAFETY: `TrayHost` vive en el mismo hilo UI; `SendMessageW` aplica recarga síncrona
        // (incluyendo Registro de autoinicio) y devuelve `1` si `RegisterHotKey` tuvo conflicto.
        hotkey_conflict = unsafe { SendMessageW(ctx.owner_hwnd, WM_APP_SETTINGS_SAVED, 0, 0) } != 0;
    }

    if hotkey_conflict {
        let effective_lang = Lang::resolve(updated.language, locale::detect_system_lang());
        let conflict_strings = Strings::for_lang(effective_lang);
        show_warning(
            hwnd,
            conflict_strings.settings_hotkey_conflict_title,
            conflict_strings.settings_hotkey_conflict_msg,
        );
    }

    // SAFETY: No existe ningún préstamo activo sobre `SettingsWndState` al destruir la ventana.
    unsafe {
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
}

fn show_warning(hwnd: HWND, title: &str, text: &str) {
    let title_w = to_wide_nul(title);
    let text_w = to_wide_nul(text);
    // SAFETY: `title_w` y `text_w` están terminadas en nulo.
    unsafe {
        MessageBoxW(
            hwnd,
            text_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONWARNING,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn create_label(
    parent: HWND,
    hinstance: *mut c_void,
    hfont: HFONT,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> HWND {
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
    ctrl
}

#[allow(clippy::too_many_arguments)]
fn create_label_wrapped(
    parent: HWND,
    hinstance: *mut c_void,
    hfont: HFONT,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> HWND {
    let cls = to_wide_nul("STATIC");
    let txt = to_wide_nul(text);
    // SAFETY: Crea control hijo estándar `STATIC` sin `SS_CENTERIMAGE` para permitir ajuste.
    let ctrl = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            txt.as_ptr(),
            WS_CHILD | WS_VISIBLE,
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
    ctrl
}

#[allow(clippy::too_many_arguments)]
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

#[allow(clippy::too_many_arguments)]
fn create_multiline_edit(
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
    // Omitir `ES_AUTOHSCROLL` y `WS_HSCROLL` es indispensable en Win32 para activar word wrap.
    // Omitir `ES_WANTRETURN` mantiene `Enter` como acción Guardar (`IDOK`).
    let style = WS_CHILD
        | WS_VISIBLE
        | WS_TABSTOP
        | WS_VSCROLL
        | (ES_MULTILINE as u32)
        | (ES_AUTOVSCROLL as u32)
        | (ES_LEFT as u32);
    // SAFETY: Crea control hijo estándar `EDIT` multilínea con borde cliente y ajuste de línea.
    let ctrl = unsafe {
        CreateWindowExW(
            WS_EX_CLIENTEDGE,
            cls.as_ptr(),
            empty.as_ptr(),
            style,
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

#[allow(clippy::too_many_arguments)]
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
            let notify_code = w_param >> 16;
            if notify_code != BN_CLICKED {
                return 0;
            }
            match cmd_id {
                IDOK => {
                    let ctx = {
                        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) }
                            as *mut SettingsWndState;
                        if ptr.is_null() {
                            None
                        } else {
                            // SAFETY: El préstamo de `state` termina en este bloque antes de
                            // llamar a `handle_save` (que puede invocar `DestroyWindow`).
                            let state = unsafe { &*ptr };
                            Some(SaveContext {
                                owner_hwnd: state.owner_hwnd,
                                lang: state.lang,
                                fallback_apps: state.base_config.fallback_apps.clone(),
                                check_updates: state.base_config.check_updates,
                            })
                        }
                    };
                    if let Some(save_ctx) = ctx {
                        handle_save(hwnd, save_ctx);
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
                    let defaults = Config::default();
                    let ptr =
                        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SettingsWndState;
                    if !ptr.is_null() {
                        // SAFETY: `ptr` es válido mientras no haya llegado `WM_NCDESTROY`.
                        let state = unsafe { &mut *ptr };
                        state.base_config = defaults.clone();
                    }
                    populate_controls(hwnd, &defaults);
                    return 0;
                }
                _ => {}
            }
        }
        WM_DPICHANGED => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SettingsWndState;
            if !ptr.is_null() && l_param != 0 {
                // SAFETY: `l_param` apunta a `RECT` y los handles GDI previos se mantienen vivos
                // hasta después de reasignar `WM_SETFONT`/`WM_SETICON`.
                let new_dpi = ((w_param & 0xFFFF) as u32).clamp(72, 384);
                let scale = new_dpi as f32 / 96.0;
                let s = |v: i32| -> i32 { (v as f32 * scale).round() as i32 };
                let suggested = unsafe { &*(l_param as *const RECT) };

                let mut wr = RECT {
                    left: 0,
                    top: 0,
                    right: s(LOGICAL_CLIENT_W),
                    bottom: s(LOGICAL_CLIENT_H),
                };
                unsafe {
                    AdjustWindowRectExForDpi(&mut wr, SETTINGS_WND_STYLE, 0, 0, new_dpi);
                    SetWindowPos(
                        hwnd,
                        ptr::null_mut(),
                        suggested.left,
                        suggested.top,
                        wr.right - wr.left,
                        wr.bottom - wr.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }

                let new_font = create_ui_font(new_dpi);
                let new_small = OwnedIcon::from_ico_bytes(ICO_APP, s(16).clamp(16, 48));
                let new_big = OwnedIcon::from_ico_bytes(ICO_APP, s(32).clamp(24, 64));

                let (_old_font, _old_small, _old_big, controls_snapshot, new_hfont) = {
                    let state = unsafe { &mut *ptr };
                    let hfont = new_font.0;
                    let old_font = std::mem::replace(&mut state._font, new_font);
                    let old_small = std::mem::replace(&mut state._icon_small, new_small);
                    let old_big = std::mem::replace(&mut state._icon_big, new_big);
                    let icon_small_raw = state._icon_small.as_ref().map(OwnedIcon::raw);
                    let icon_big_raw = state._icon_big.as_ref().map(OwnedIcon::raw);
                    if let Some(ic) = icon_small_raw {
                        unsafe {
                            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, ic as LPARAM);
                        }
                    }
                    if let Some(ic) = icon_big_raw {
                        unsafe {
                            SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, ic as LPARAM);
                        }
                    }
                    (old_font, old_small, old_big, state.controls.clone(), hfont)
                };

                for &(ctrl, rect) in &controls_snapshot {
                    unsafe {
                        SendMessageW(ctrl, WM_SETFONT, new_hfont as WPARAM, 1);
                        MoveWindow(
                            ctrl,
                            s(rect.left),
                            s(rect.top),
                            s(rect.width()),
                            s(rect.height()),
                            1,
                        );
                    }
                }
                let excluded_ctrl = unsafe { GetDlgItem(hwnd, IDC_EXCLUDED_APPS) };
                if !excluded_ctrl.is_null() {
                    // Fuerza el recálculo del word wrap tras cambiar fuente y tamaño.
                    unsafe {
                        SendMessageW(excluded_ctrl, EM_SETRECT, 0, 0);
                        InvalidateRect(excluded_ctrl, ptr::null(), 1);
                    }
                }
                unsafe {
                    InvalidateRect(hwnd, ptr::null(), 1);
                }
                // `_old_font`, `_old_small` y `_old_big` se liberan aquí de forma segura.
            }
            return 0;
        }
        WM_CLOSE => {
            unsafe {
                DestroyWindow(hwnd);
            }
            return 0;
        }
        WM_NCDESTROY => {
            ACTIVE_SETTINGS_HWND.store(0, Ordering::Release);
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut SettingsWndState;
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
