use std::cell::RefCell;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, FindWindowW,
    GWLP_USERDATA, GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId, HICON, HMENU,
    LR_DEFAULTCOLOR, MB_ICONWARNING, MB_OK, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, MessageBoxW, PBT_APMSUSPEND, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SM_CXSMICON, SW_SHOWNORMAL, SetForegroundWindow, SetMenuDefaultItem,
    SetWindowLongPtrW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    UnregisterClassW, WM_APP, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_DPICHANGED, WM_ENDSESSION,
    WM_HOTKEY, WM_LBUTTONDBLCLK, WM_MBUTTONUP, WM_NULL, WM_POWERBROADCAST, WM_QUERYENDSESSION,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_OVERLAPPED,
    WTS_CONSOLE_DISCONNECT, WTS_SESSION_LOCK,
};

use super::WinError;
use super::autostart;
use super::dpi;
use super::hook::{self, MouseHook};
use super::hotkey::{PAUSE_HOTKEY_ID, PauseHotkey};
use super::locale;
use super::osd::OsdWindow;
use super::paths::{self, ConfigMode};
use super::settings_window::{self, WM_APP_SETTINGS_SAVED};
use super::window_watch::{self, WindowWatcher};
use super::worker::{WorkerConfig, WorkerHandle};
use crate::core::config::{BackendSetting, Config, ParsedHotkey};
use crate::core::i18n::{Lang, Strings};

const TRAY_ICON_UID: u32 = 1;
const WM_TRAY_ICON: u32 = WM_APP + 1;
/// Mensaje enviado desde una segunda instancia para abrir o enfocar Configuración.
pub const WM_APP_SHOW_SETTINGS: u32 = WM_APP + 3;

const IDM_STATUS: usize = 1001;
const IDM_SETTINGS: usize = 1002;
const IDM_TOGGLE_PAUSE: usize = 1003;
const IDM_RELOAD_CONFIG: usize = 1004;
const IDM_OPEN_CONFIG: usize = 1005;
const IDM_TOGGLE_AUTOSTART: usize = 1006;
const IDM_EXIT: usize = 1007;

const ICO_TRAY_LIGHT: &[u8] = include_bytes!("../../../assets/icons/tray_light.ico");
const ICO_TRAY_DARK: &[u8] = include_bytes!("../../../assets/icons/tray_dark.ico");
const ICO_TRAY_LIGHT_PAUSED: &[u8] = include_bytes!("../../../assets/icons/tray_light_paused.ico");
const ICO_TRAY_DARK_PAUSED: &[u8] = include_bytes!("../../../assets/icons/tray_dark_paused.ico");

const WINDOW_CLASS_UTF16: &[u16] = &[
    b'D' as u16,
    b'u' as u16,
    b'a' as u16,
    b'l' as u16,
    b'Z' as u16,
    b'o' as u16,
    b'o' as u16,
    b'm' as u16,
    b'H' as u16,
    b'o' as u16,
    b's' as u16,
    b't' as u16,
    b'W' as u16,
    b'n' as u16,
    b'd' as u16,
    0,
];

const WINDOW_TITLE_UTF16: &[u16] = &[
    b'D' as u16,
    b'u' as u16,
    b'a' as u16,
    b'l' as u16,
    b'Z' as u16,
    b'o' as u16,
    b'o' as u16,
    b'm' as u16,
    0,
];

/// Notifica a la instancia ya activa de DualZoom que abra o enfoque la ventana de Configuración.
pub fn notify_existing_instance_show_settings() -> bool {
    // SAFETY: `WINDOW_CLASS_UTF16` es estática terminada en nulo.
    let hwnd = unsafe { FindWindowW(WINDOW_CLASS_UTF16.as_ptr(), ptr::null()) };
    if hwnd.is_null() {
        return false;
    }

    let mut pid: u32 = 0;
    // SAFETY: `hwnd` es válido y `pid` apunta a un `u32` en stack.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 {
            AllowSetForegroundWindow(pid);
        }
        PostMessageW(hwnd, WM_APP_SHOW_SETTINGS, 0, 0) != 0
    }
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Wrapper RAII para `HICON`.
pub(super) struct OwnedIcon(HICON);

impl OwnedIcon {
    /// Crea un `HICON` pixel-perfect eligiendo el frame adecuado de un `.ico` multi-DPI embebido.
    pub(super) fn from_ico_bytes(ico: &[u8], target_px: i32) -> Option<Self> {
        let frame = select_ico_frame(ico, target_px)?;
        // SAFETY: `frame` apunta a un PNG/DIB válido dentro del `.ico` estático y `0x00030000`
        // es la versión estándar requerida por `CreateIconFromResourceEx`.
        let hicon = unsafe {
            CreateIconFromResourceEx(
                frame.as_ptr(),
                frame.len() as u32,
                1,
                0x0003_0000,
                target_px,
                target_px,
                LR_DEFAULTCOLOR,
            )
        };
        if hicon.is_null() {
            None
        } else {
            Some(Self(hicon))
        }
    }

    pub(super) const fn raw(&self) -> HICON {
        self.0
    }
}

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` proviene de `CreateIconFromResourceEx` y se libera una sola vez.
            unsafe {
                DestroyIcon(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

/// Parsea la cabecera estándar `ICONDIR` + `ICONDIRENTRY` en Rust puro y selecciona el frame
/// cuya resolución sea igual o inmediatamente superior a `target_px`.
fn select_ico_frame(ico: &[u8], target_px: i32) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }

    let mut best_ge: Option<(i32, &[u8])> = None;
    let mut best_largest: Option<(i32, &[u8])> = None;

    for i in 0..count {
        let base = 6 + i * 16;
        let w = if ico[base] == 0 {
            256
        } else {
            ico[base] as i32
        };
        let size =
            u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                as usize;
        let offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;

        if offset.checked_add(size).is_none_or(|end| end > ico.len()) {
            continue;
        }
        let slice = &ico[offset..offset + size];

        if w >= target_px && best_ge.is_none_or(|(bw, _)| w < bw) {
            best_ge = Some((w, slice));
        }
        if best_largest.is_none_or(|(bw, _)| w > bw) {
            best_largest = Some((w, slice));
        }
    }

    best_ge.or(best_largest).map(|(_, s)| s)
}

struct TrayIcons {
    light: Option<OwnedIcon>,
    dark: Option<OwnedIcon>,
    light_paused: Option<OwnedIcon>,
    dark_paused: Option<OwnedIcon>,
}

fn tray_icon_size_for_window(hwnd: HWND) -> i32 {
    if !hwnd.is_null() {
        // SAFETY: `GetDpiForWindow` y `GetSystemMetricsForDpi` no tienen precondiciones de memoria.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi > 0 {
            return unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.clamp(16, 48);
        }
    }
    // SAFETY: Respaldo al DPI de sistema si `hwnd` aún no devuelve DPI.
    unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 48)
}

fn is_immersive_color_set(l_param: LPARAM) -> bool {
    if l_param == 0 {
        return true;
    }
    const TARGET: &[u8] = b"ImmersiveColorSet";
    let ptr = l_param as *const u16;
    // SAFETY: En `WM_SETTINGCHANGE`, `l_param != 0` apunta a una cadena UTF-16 terminada en nulo.
    for (i, &b) in TARGET.iter().enumerate() {
        let ch = unsafe { *ptr.add(i) };
        if ch != b as u16 {
            return false;
        }
    }
    unsafe { *ptr.add(TARGET.len()) == 0 }
}

fn show_warning_box(hwnd: HWND, title: &str, text: &str) {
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

impl TrayIcons {
    fn load_for_px(px: i32) -> Self {
        let px = px.clamp(16, 48);
        Self {
            light: OwnedIcon::from_ico_bytes(ICO_TRAY_LIGHT, px),
            dark: OwnedIcon::from_ico_bytes(ICO_TRAY_DARK, px),
            light_paused: OwnedIcon::from_ico_bytes(ICO_TRAY_LIGHT_PAUSED, px),
            dark_paused: OwnedIcon::from_ico_bytes(ICO_TRAY_DARK_PAUSED, px),
        }
    }

    fn pick(&self, light_taskbar: bool, paused: bool) -> HICON {
        let icon = match (light_taskbar, paused) {
            (false, false) => self.light.as_ref(),
            (true, false) => self.dark.as_ref(),
            (false, true) => self.light_paused.as_ref(),
            (true, true) => self.dark_paused.as_ref(),
        };
        icon.map_or(ptr::null_mut(), OwnedIcon::raw)
    }
}

/// Consulta `HKCU\...\Themes\Personalize\SystemUsesLightTheme` para elegir ícono claro u oscuro.
fn is_taskbar_light_theme() -> bool {
    let subkey = to_wide_nul(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = to_wide_nul("SystemUsesLightTheme");
    let mut hkey: HKEY = ptr::null_mut();

    // SAFETY: Consulta de solo lectura sobre la rama `HKCU` del usuario actual.
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS || hkey.is_null() {
        return false;
    }

    let mut reg_type = 0u32;
    let mut dword_val = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `dword_val` tiene tamaño exacto de `REG_DWORD` y `hkey` se cierra a continuación.
    let q_status = unsafe {
        RegQueryValueExW(
            hkey,
            value.as_ptr(),
            ptr::null(),
            &mut reg_type,
            (&mut dword_val as *mut u32) as *mut u8,
            &mut size,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }

    q_status == ERROR_SUCCESS && reg_type == REG_DWORD && dword_val != 0
}

struct PopupMenuGuard(HMENU);

impl Drop for PopupMenuGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` fue creado por `CreatePopupMenu` y se libera una sola vez.
            unsafe {
                DestroyMenu(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

/// Estado interno propietario de todos los subsistemas en ejecución.
///
/// El orden de campos garantiza la secuencia de `Drop` segura:
/// `_mouse_hook` → `_window_watcher` → `worker` → `pause_hotkey` → `osd` → `icons`.
struct AppState {
    _mouse_hook: MouseHook,
    _window_watcher: Option<WindowWatcher>,
    worker: WorkerHandle,
    pause_hotkey: Option<PauseHotkey>,
    osd: OsdWindow,
    icons: TrayIcons,
    hwnd: HWND,
    taskbar_created_msg: u32,
    config: Config,
    config_mode: ConfigMode,
    backend_override: Option<BackendSetting>,
    verbose: bool,
    lang: Lang,
    is_light_taskbar: bool,
    tray_icon_px: i32,
    tray_added: bool,
}

enum ReloadOutcome {
    Ok { conflict: bool, lang: Lang },
    Err { lang: Lang },
}

impl AppState {
    fn strings(&self) -> &'static Strings {
        Strings::for_lang(self.lang)
    }

    fn build_nid(&self) -> NOTIFYICONDATAW {
        let paused = hook::is_paused();
        let tip_text = if paused {
            self.strings().tray_tooltip_paused
        } else {
            self.strings().tray_tooltip_active
        };

        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_UID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = self.icons.pick(self.is_light_taskbar, paused);

        for (dst, src) in nid.szTip.iter_mut().take(127).zip(tip_text.encode_utf16()) {
            *dst = src;
        }
        nid
    }

    fn add_tray_icon(&mut self) {
        let nid = self.build_nid();
        // SAFETY: `nid.cbSize` y `nid.hWnd` son válidos.
        if unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0 {
            self.tray_added = true;
        }
    }

    fn refresh_tray_icon(&mut self) {
        if !self.tray_added {
            self.add_tray_icon();
            return;
        }
        let nid = self.build_nid();
        // SAFETY: Actualiza ícono y tooltip de la entrada ya registrada.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) } == 0 {
            self.add_tray_icon();
        }
    }

    fn remove_tray_icon(&mut self) {
        if !self.tray_added {
            return;
        }
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_UID;
        // SAFETY: Elimina el ícono de la bandeja al cerrar DualZoom.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.tray_added = false;
    }

    fn on_toggle_pause(&mut self) {
        let now_paused = hook::toggle_paused();
        self.refresh_tray_icon();
        if self.config.show_osd {
            let label = if now_paused {
                self.strings().osd_paused
            } else {
                self.strings().osd_active
            };
            self.osd.show(label, !now_paused);
        }
        if self.verbose {
            println!(
                "[tray] Status: {}",
                if now_paused { "PAUSED" } else { "ACTIVE" }
            );
        }
    }

    /// Recarga `config.ini` en caliente.
    fn on_reload_config(&mut self) -> ReloadOutcome {
        let Ok(loaded) = paths::load_or_create_config() else {
            return ReloadOutcome::Err { lang: self.lang };
        };

        self.config_mode = loaded.mode;
        self.config = loaded.config;
        self.lang = Lang::resolve(self.config.language, locale::detect_system_lang());
        if !self.config.show_osd {
            self.osd.hide();
        }

        window_watch::set_excluded_apps(self.config.excluded_apps.clone());
        hook::set_active_trigger(self.config.trigger);

        let worker_cfg =
            WorkerConfig::from_config(&self.config, self.backend_override, self.verbose);
        self.worker.reload_config(worker_cfg);

        // Re-registrar pause_hotkey limpiando el anterior primero.
        self.pause_hotkey = None;
        let mut hotkey_conflict = false;
        if let Ok(Some(hk)) = ParsedHotkey::parse(&self.config.pause_hotkey) {
            match PauseHotkey::register(self.hwnd, hk) {
                Ok(registered) => self.pause_hotkey = Some(registered),
                Err(err) => {
                    hotkey_conflict = true;
                    if self.verbose {
                        eprintln!(
                            "[tray] Failed to register pause_hotkey '{}': {err}",
                            self.config.pause_hotkey
                        );
                    }
                }
            }
        }

        // Sincronizar entrada de autoinicio en Registro con config.ini respetando modo portable.
        let _ = autostart::sync_for_mode(self.config_mode.is_portable(), self.config.autostart);

        self.refresh_tray_icon();
        ReloadOutcome::Ok {
            conflict: hotkey_conflict,
            lang: self.lang,
        }
    }

    fn settings_open_params(&self) -> (HWND, Config, Lang) {
        (self.hwnd, self.config.clone(), self.lang)
    }

    fn on_toggle_autostart(&mut self) -> Option<bool> {
        let portable = self.config_mode.is_portable();
        let new_state = !autostart::is_enabled_for_mode(portable);
        if autostart::sync_for_mode(portable, new_state).is_ok() {
            self.config.autostart = new_state;
            let _ = paths::update_autostart_setting(new_state);
            Some(new_state)
        } else {
            None
        }
    }

    fn on_theme_or_dpi_changed(&mut self, forced_dpi: Option<u32>) {
        let new_light = is_taskbar_light_theme();
        let new_px = if let Some(dpi) = forced_dpi {
            // SAFETY: `GetSystemMetricsForDpi` no tiene precondiciones de memoria.
            unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi.clamp(72, 384)) }.clamp(16, 48)
        } else {
            tray_icon_size_for_window(self.hwnd)
        };
        if new_light == self.is_light_taskbar && new_px == self.tray_icon_px {
            return;
        }
        self.is_light_taskbar = new_light;
        self.tray_icon_px = new_px;
        let new_icons = TrayIcons::load_for_px(new_px);
        let _old_icons = std::mem::replace(&mut self.icons, new_icons);
        self.refresh_tray_icon();
        // `_old_icons` se destruye solo después de actualizar el ícono en la bandeja.
    }

    fn build_context_menu(&self) -> Option<(HWND, PopupMenuGuard)> {
        // SAFETY: `CreatePopupMenu` no tiene precondiciones de memoria.
        let raw_menu = unsafe { CreatePopupMenu() };
        if raw_menu.is_null() {
            return None;
        }
        let menu = PopupMenuGuard(raw_menu);
        let s = self.strings();
        let paused = hook::is_paused();

        let status_label = format!(
            "DualZoom {} — {}",
            env!("CARGO_PKG_VERSION"),
            if paused {
                s.menu_status_paused
            } else {
                s.menu_status_active
            }
        );
        append_menu_item(menu.0, MF_STRING | MF_GRAYED, IDM_STATUS, &status_label);
        append_menu_separator(menu.0);

        append_menu_item(menu.0, MF_STRING, IDM_SETTINGS, s.menu_settings);
        // SAFETY: Resalta "Configuración..." en negrita como acción predeterminada (doble clic).
        unsafe {
            SetMenuDefaultItem(menu.0, IDM_SETTINGS as u32, 0);
        }
        let pause_base = if paused { s.menu_resume } else { s.menu_pause };
        let pause_label =
            if self.pause_hotkey.is_some() && !self.config.pause_hotkey.trim().is_empty() {
                format!("{pause_base}\t{}", self.config.pause_hotkey.trim())
            } else {
                pause_base.to_string()
            };
        append_menu_item(menu.0, MF_STRING, IDM_TOGGLE_PAUSE, &pause_label);
        append_menu_separator(menu.0);
        append_menu_item(menu.0, MF_STRING, IDM_RELOAD_CONFIG, s.menu_reload_config);
        append_menu_item(menu.0, MF_STRING, IDM_OPEN_CONFIG, s.menu_open_config);
        append_menu_separator(menu.0);

        let auto_flags = if autostart::is_enabled_for_mode(self.config_mode.is_portable()) {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING | MF_UNCHECKED
        };
        append_menu_item(menu.0, auto_flags, IDM_TOGGLE_AUTOSTART, s.menu_autostart);
        append_menu_separator(menu.0);
        append_menu_item(menu.0, MF_STRING, IDM_EXIT, s.menu_exit);

        Some((self.hwnd, menu))
    }
}

fn append_menu_item(menu: HMENU, flags: u32, id: usize, label: &str) {
    let wide = to_wide_nul(label);
    // SAFETY: `menu` es un `HMENU` válido y `wide` es una cadena UTF-16 terminada en nulo.
    unsafe {
        AppendMenuW(menu, flags, id, wide.as_ptr());
    }
}

fn append_menu_separator(menu: HMENU) {
    // SAFETY: `MF_SEPARATOR` ignora `uidnewitem` y `lpnewitem`.
    unsafe {
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
    }
}

/// Host principal RAII de la ventana oculta, bandeja del sistema, atajos y eventos de sesión.
pub struct TrayHost {
    hwnd: HWND,
    hinstance: HINSTANCE,
    wts_registered: bool,
    state: Option<Box<RefCell<AppState>>>,
}

impl TrayHost {
    pub fn start(
        config: Config,
        backend_override: Option<BackendSetting>,
        verbose: bool,
    ) -> Result<Self, WinError> {
        // SAFETY: `GetModuleHandleW(null)` devuelve el `HMODULE` del ejecutable actual.
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(tray_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: WINDOW_CLASS_UTF16.as_ptr(),
            hIconSm: ptr::null_mut(),
        };

        // SAFETY: `wc` está inicializado y `WINDOW_CLASS_UTF16` es estática terminada en nulo.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            return Err(WinError::last("RegisterClassExW(DualZoomHostWnd)"));
        }

        // SAFETY: Ventana top-level oculta (sin `WS_VISIBLE`) capaz de recibir mensajes broadcast.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                WINDOW_CLASS_UTF16.as_ptr(),
                WINDOW_TITLE_UTF16.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            let err = WinError::last("CreateWindowExW(DualZoomHostWnd)");
            unsafe {
                UnregisterClassW(WINDOW_CLASS_UTF16.as_ptr(), hinstance);
            }
            return Err(err);
        }

        // SAFETY: Registra notificaciones de bloqueo/desbloqueo de sesión.
        let wts_registered =
            unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) != 0 };

        let taskbar_msg_name = to_wide_nul("TaskbarCreated");
        // SAFETY: `RegisterWindowMessageW` acepta cualquier cadena UTF-16 terminada en nulo.
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(taskbar_msg_name.as_ptr()) };

        // Sincronizar autostart inicial con config.ini (en modo portable con `autostart = false`
        // nunca toca el Registro de Windows).
        let config_mode = paths::config_mode();
        let _ = autostart::sync_for_mode(config_mode.is_portable(), config.autostart);

        let pause_hotkey = match ParsedHotkey::parse(&config.pause_hotkey) {
            Ok(Some(hk)) => match PauseHotkey::register(hwnd, hk) {
                Ok(reg) => Some(reg),
                Err(err) => {
                    if verbose {
                        eprintln!(
                            "[tray] Failed to register pause_hotkey '{}': {err}",
                            config.pause_hotkey
                        );
                    }
                    None
                }
            },
            _ => None,
        };

        window_watch::init_self_integrity();
        window_watch::set_excluded_apps(config.excluded_apps.clone());

        let worker_cfg = WorkerConfig::from_config(&config, backend_override, verbose);
        let worker = match WorkerHandle::spawn(worker_cfg) {
            Ok(w) => w,
            Err(err) => {
                drop(pause_hotkey);
                cleanup_window_on_init_err(hwnd, hinstance, wts_registered);
                return Err(err);
            }
        };

        let window_watcher = WindowWatcher::install().ok();
        let mouse_hook = match MouseHook::install(worker.wake_event_handle(), config.trigger) {
            Ok(h) => h,
            Err(err) => {
                drop(window_watcher);
                drop(worker);
                drop(pause_hotkey);
                cleanup_window_on_init_err(hwnd, hinstance, wts_registered);
                return Err(err);
            }
        };

        let lang = Lang::resolve(config.language, locale::detect_system_lang());
        let tray_icon_px = tray_icon_size_for_window(hwnd);
        let osd = OsdWindow::new(hinstance);
        let mut inner = AppState {
            _mouse_hook: mouse_hook,
            _window_watcher: window_watcher,
            worker,
            pause_hotkey,
            osd,
            icons: TrayIcons::load_for_px(tray_icon_px),
            hwnd,
            taskbar_created_msg,
            config,
            config_mode,
            backend_override,
            verbose,
            lang,
            is_light_taskbar: is_taskbar_light_theme(),
            tray_icon_px,
            tray_added: false,
        };
        inner.add_tray_icon();

        let state = Box::new(RefCell::new(inner));
        let state_ptr = (&*state as *const RefCell<AppState>) as isize;
        // SAFETY: `state` vive en heap (`Box<RefCell<AppState>>`) y el puntero se borra a `0`
        // en `TrayHost::drop` antes de llamar a `DestroyWindow` y liberar `state`.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);
        }

        Ok(Self {
            hwnd,
            hinstance,
            wts_registered,
            state: Some(state),
        })
    }

    pub fn active_backend(&self) -> crate::platform::PinchBackend {
        self.state
            .as_ref()
            .expect("TrayHost state siempre inicializado")
            .borrow()
            .worker
            .active_backend()
    }

    pub fn active_lang(&self) -> Lang {
        self.state
            .as_ref()
            .expect("TrayHost state siempre inicializado")
            .borrow()
            .lang
    }
}

impl Drop for TrayHost {
    fn drop(&mut self) {
        settings_window::close_if_open();

        if !self.hwnd.is_null() {
            // Desvincula primero `GWLP_USERDATA` para que ningún mensaje final toque `AppState`.
            // SAFETY: `self.hwnd` es válida en este punto.
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            }
        }

        if let Some(state) = self.state.take() {
            if let Ok(mut inner) = state.try_borrow_mut() {
                inner.remove_tray_icon();
            }
            // `state` cae aquí en orden seguro: hook → watcher → worker → hotkey → icons.
            drop(state);
        }

        if !self.hwnd.is_null() {
            if self.wts_registered {
                // SAFETY: `self.hwnd` fue registrada previamente en `start`.
                unsafe {
                    WTSUnRegisterSessionNotification(self.hwnd);
                }
                self.wts_registered = false;
            }
            // SAFETY: `self.hwnd` pertenece a este proceso y ya no tiene `GWLP_USERDATA`.
            unsafe {
                DestroyWindow(self.hwnd);
            }
            self.hwnd = ptr::null_mut();
        }

        // SAFETY: Desregistra la clase tras destruir la ventana.
        unsafe {
            UnregisterClassW(WINDOW_CLASS_UTF16.as_ptr(), self.hinstance);
        }
    }
}

fn cleanup_window_on_init_err(hwnd: HWND, hinstance: HINSTANCE, wts_registered: bool) {
    if wts_registered {
        unsafe {
            WTSUnRegisterSessionNotification(hwnd);
        }
    }
    unsafe {
        DestroyWindow(hwnd);
        UnregisterClassW(WINDOW_CLASS_UTF16.as_ptr(), hinstance);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` contiene `0` o un `*const RefCell<AppState>` válido durante el bucle.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<AppState>;

    if !ptr.is_null() {
        // SAFETY: `tray_wnd_proc` corre únicamente en el hilo UI; `RefCell` previene aliasing UB
        // ante mensajes reentrantes de `TrackPopupMenuEx`, `MessageBoxW` o `ShellExecuteW`.
        let cell = unsafe { &*ptr };

        let is_taskbar_created = cell
            .try_borrow()
            .is_ok_and(|s| s.taskbar_created_msg != 0 && msg == s.taskbar_created_msg);
        if is_taskbar_created {
            if let Ok(mut state) = cell.try_borrow_mut() {
                state.tray_added = false;
                state.add_tray_icon();
            }
            return 0;
        }

        match msg {
            WM_APP_SETTINGS_SAVED => {
                let outcome = cell.try_borrow_mut().map(|mut s| s.on_reload_config()).ok();
                return match outcome {
                    Some(ReloadOutcome::Ok { conflict: true, .. }) => 1,
                    _ => 0,
                };
            }
            WM_APP_SHOW_SETTINGS => {
                let params = cell.try_borrow().map(|s| s.settings_open_params()).ok();
                if let Some((owner, cfg, lang)) = params {
                    settings_window::open_or_focus(owner, &cfg, lang);
                }
                return 0;
            }
            WM_TRAY_ICON => {
                let mouse_msg = (l_param as u32) & 0xFFFF;
                match mouse_msg {
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        let built = cell.try_borrow().ok().and_then(|s| s.build_context_menu());
                        if let Some((owner_hwnd, menu)) = built {
                            let pt = dpi::cursor_position().unwrap_or_default();
                            // SAFETY: Ningún préstamo de `AppState` está activo durante el bucle modal.
                            unsafe {
                                SetForegroundWindow(owner_hwnd);
                                TrackPopupMenuEx(
                                    menu.0,
                                    TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
                                    pt.x,
                                    pt.y,
                                    owner_hwnd,
                                    ptr::null(),
                                );
                                PostMessageW(owner_hwnd, WM_NULL, 0, 0);
                            }
                        }
                    }
                    WM_LBUTTONDBLCLK => {
                        let params = cell.try_borrow().map(|s| s.settings_open_params()).ok();
                        if let Some((owner, cfg, lang)) = params {
                            settings_window::open_or_focus(owner, &cfg, lang);
                        }
                    }
                    WM_MBUTTONUP => {
                        if let Ok(mut state) = cell.try_borrow_mut() {
                            state.on_toggle_pause();
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            WM_COMMAND => {
                let cmd_id = w_param & 0xFFFF;
                match cmd_id {
                    IDM_SETTINGS => {
                        let params = cell.try_borrow().map(|s| s.settings_open_params()).ok();
                        if let Some((owner, cfg, lang)) = params {
                            settings_window::open_or_focus(owner, &cfg, lang);
                        }
                    }
                    IDM_TOGGLE_PAUSE => {
                        if let Ok(mut state) = cell.try_borrow_mut() {
                            state.on_toggle_pause();
                        }
                    }
                    IDM_RELOAD_CONFIG => {
                        let outcome = cell.try_borrow_mut().map(|mut s| s.on_reload_config()).ok();
                        match outcome {
                            Some(ReloadOutcome::Ok {
                                conflict: true,
                                lang,
                            }) => {
                                let strings = Strings::for_lang(lang);
                                show_warning_box(
                                    hwnd,
                                    strings.settings_hotkey_conflict_title,
                                    strings.settings_hotkey_conflict_msg,
                                );
                            }
                            Some(ReloadOutcome::Err { lang }) => {
                                let strings = Strings::for_lang(lang);
                                show_warning_box(
                                    hwnd,
                                    strings.tray_error_title,
                                    strings.tray_reload_config_error,
                                );
                            }
                            _ => {}
                        }
                    }
                    IDM_OPEN_CONFIG => {
                        let lang = cell.try_borrow().map(|s| s.lang).unwrap_or(Lang::En);
                        let Ok(loaded) = paths::load_or_create_config() else {
                            let strings = Strings::for_lang(lang);
                            show_warning_box(
                                hwnd,
                                strings.tray_error_title,
                                strings.tray_open_config_error,
                            );
                            return 0;
                        };
                        let op = to_wide_nul("open");
                        let file = to_wide_nul(&loaded.path.to_string_lossy());
                        // SAFETY: Abre `config.ini` con el editor predeterminado del usuario.
                        let res = unsafe {
                            ShellExecuteW(
                                hwnd,
                                op.as_ptr(),
                                file.as_ptr(),
                                ptr::null(),
                                ptr::null(),
                                SW_SHOWNORMAL,
                            )
                        };
                        if (res as isize) <= 32 {
                            let strings = Strings::for_lang(lang);
                            show_warning_box(
                                hwnd,
                                strings.tray_error_title,
                                strings.tray_open_config_error,
                            );
                        }
                    }
                    IDM_TOGGLE_AUTOSTART => {
                        let toggled = cell
                            .try_borrow_mut()
                            .ok()
                            .and_then(|mut s| s.on_toggle_autostart());
                        if let Some(new_state) = toggled {
                            settings_window::sync_external_autostart(new_state);
                        }
                    }
                    IDM_EXIT => {
                        settings_window::close_if_open();
                        hook::force_cancel_and_reset();
                        // SAFETY: Termina el bucle `GetMessageW` limpiamente.
                        unsafe {
                            PostQuitMessage(0);
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            WM_HOTKEY if w_param as i32 == PAUSE_HOTKEY_ID => {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    state.on_toggle_pause();
                }
                return 0;
            }
            WM_SETTINGCHANGE => {
                if is_immersive_color_set(l_param) {
                    if let Ok(mut state) = cell.try_borrow_mut() {
                        state.on_theme_or_dpi_changed(None);
                    }
                }
                return 0;
            }
            WM_DPICHANGED => {
                let new_dpi = ((w_param & 0xFFFF) as u32).clamp(72, 384);
                hook::refresh_drag_threshold_for_dpi(new_dpi);
                if let Ok(mut state) = cell.try_borrow_mut() {
                    state.on_theme_or_dpi_changed(Some(new_dpi));
                }
                return 0;
            }
            WM_WTSSESSION_CHANGE => {
                let event = w_param as u32;
                if event == WTS_SESSION_LOCK || event == WTS_CONSOLE_DISCONNECT {
                    hook::force_cancel_and_reset();
                }
                return 0;
            }
            WM_POWERBROADCAST => {
                if w_param as u32 == PBT_APMSUSPEND {
                    hook::force_cancel_and_reset();
                }
                return 1;
            }
            WM_QUERYENDSESSION => {
                hook::force_cancel_and_reset();
                return 1;
            }
            WM_ENDSESSION => {
                if w_param != 0 {
                    hook::force_cancel_and_reset();
                    unsafe {
                        PostQuitMessage(0);
                    }
                }
                return 0;
            }
            WM_CLOSE => {
                hook::force_cancel_and_reset();
                unsafe {
                    PostQuitMessage(0);
                }
                return 0;
            }
            _ => {}
        }
    }

    // SAFETY: Delegación estándar a `DefWindowProcW`.
    unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ico_files_load_valid_hicons_at_multiple_dpis() {
        for dpi_px in [16, 20, 24, 32] {
            for ico in [
                ICO_TRAY_LIGHT,
                ICO_TRAY_DARK,
                ICO_TRAY_LIGHT_PAUSED,
                ICO_TRAY_DARK_PAUSED,
            ] {
                let icon = OwnedIcon::from_ico_bytes(ico, dpi_px)
                    .expect("CreateIconFromResourceEx debe crear HICON válido");
                assert!(!icon.raw().is_null());
            }
        }
    }

    #[test]
    fn tray_host_full_raii_lifecycle() {
        let _guard = hook::test_hook_lock();
        // Usa atajo inocuo para evitar colisión durante pruebas.
        let cfg = Config {
            pause_hotkey: "Ctrl+Alt+Shift+F24".to_string(),
            autostart: false,
            ..Config::default()
        };
        let host = TrayHost::start(cfg, None, false).expect("TrayHost debe iniciar limpiamente");
        assert!(matches!(host.active_lang(), Lang::Es | Lang::En));
        drop(host);
    }
}
