use std::ffi::c_void;
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE,
    WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, FW_SEMIBOLD, GetDC, GetTextExtentPoint32W, OUT_DEFAULT_PRECIS,
    RGBQUAD, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_TOPMOST,
    KillTimer, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UnregisterClassW, UpdateLayeredWindow, WM_DESTROY, WM_NCDESTROY, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::dpi;

const OSD_CLASS_UTF16: &[u16] = &[
    b'D' as u16,
    b'u' as u16,
    b'a' as u16,
    b'l' as u16,
    b'Z' as u16,
    b'o' as u16,
    b'o' as u16,
    b'm' as u16,
    b'O' as u16,
    b's' as u16,
    b'd' as u16,
    b'W' as u16,
    b'n' as u16,
    b'd' as u16,
    0,
];

const TIMER_OSD_HOLD: usize = 1;
const TIMER_OSD_FADE: usize = 2;

const HOLD_MS: u32 = 1050;
const FADE_TICK_MS: u32 = 20;
const MAX_ALPHA: u8 = 232;
const FADE_STEP: u8 = 20;

const OSD_SCALE: f32 = 1.5;
const BASE_MIN_WIDTH: f32 = 152.0 * OSD_SCALE; // 228.0 px a 96 DPI
const BASE_HEIGHT: f32 = 42.0 * OSD_SCALE; // 63.0 px a 96 DPI
const BASE_RADIUS: f32 = 12.0 * OSD_SCALE; // 18.0 px a 96 DPI
const BASE_DOT_CX: f32 = 22.0 * OSD_SCALE; // 33.0 px a 96 DPI
const BASE_DOT_R: f32 = 4.5 * OSD_SCALE; // 6.75 px a 96 DPI
const BASE_TEXT_LEFT: f32 = 34.0 * OSD_SCALE; // 51.0 px a 96 DPI
const BASE_TEXT_RIGHT_PAD: f32 = 14.0 * OSD_SCALE; // 21.0 px a 96 DPI
const BASE_TEXT_SIDE_BREATHING: f32 = 28.0; // margen interno combinado para centrar etiquetas largas
const BASE_FONT_PT: f32 = 10.5 * OSD_SCALE; // 15.75 pt

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OsdMetrics {
    pub w: i32,
    pub h: i32,
    pub radius: f32,
    pub dot_cx: f32,
    pub dot_r: f32,
    pub border_px: f32,
    pub text_left: i32,
    pub text_right: i32,
    pub font_height: i32,
}

pub(crate) fn compute_font_height(dpi: u32) -> i32 {
    -((BASE_FONT_PT * (dpi as f32) / 72.0).round() as i32)
}

pub(crate) fn compute_osd_metrics(dpi: u32, measured_text_w: i32) -> OsdMetrics {
    let factor = (dpi as f32) / 96.0;
    let scale = |px: f32| -> i32 { (px * factor).round() as i32 };

    let min_w = scale(BASE_MIN_WIDTH);
    let h = scale(BASE_HEIGHT);
    let text_left = scale(BASE_TEXT_LEFT);
    let right_pad = scale(BASE_TEXT_RIGHT_PAD);
    let needed_w = text_left + measured_text_w.max(0) + scale(BASE_TEXT_SIDE_BREATHING) + right_pad;
    let w = needed_w.max(min_w);

    OsdMetrics {
        w,
        h,
        radius: BASE_RADIUS * factor,
        dot_cx: BASE_DOT_CX * factor,
        dot_r: BASE_DOT_R * factor,
        border_px: (1.5 * factor).max(1.35),
        text_left,
        text_right: w - right_pad,
        font_height: compute_font_height(dpi),
    }
}

struct OsdState {
    alpha: u8,
    fading: bool,
    visible: bool,
}

/// Ventana flotante OSD click-through con pill oscuro antialiasing y fade-out suave.
pub struct OsdWindow {
    hwnd: HWND,
    hinstance: HINSTANCE,
    class_registered: bool,
}

impl OsdWindow {
    pub fn new(hinstance: HINSTANCE) -> Self {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(osd_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: OSD_CLASS_UTF16.as_ptr(),
            hIconSm: ptr::null_mut(),
        };

        // SAFETY: `wc` está completamente inicializado y `OSD_CLASS_UTF16` es estática terminada en nulo.
        let atom = unsafe { RegisterClassExW(&wc) };
        let class_registered = atom != 0;
        if !class_registered {
            // SAFETY: `GetLastError` refleja el fallo inmediato de `RegisterClassExW`.
            let err = unsafe { GetLastError() };
            if err != ERROR_CLASS_ALREADY_EXISTS {
                return Self {
                    hwnd: ptr::null_mut(),
                    hinstance,
                    class_registered: false,
                };
            }
        }

        let empty = [0u16];
        // SAFETY: Crea una ventana `WS_POPUP` layered no activable y click-through.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                OSD_CLASS_UTF16.as_ptr(),
                empty.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };

        if !hwnd.is_null() {
            let state = Box::new(OsdState {
                alpha: MAX_ALPHA,
                fading: false,
                visible: false,
            });
            // SAFETY: `state` se libera exactamente una vez en `WM_NCDESTROY`.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
            }
        } else if class_registered {
            // SAFETY: Limpieza de la clase registrada si falló la creación de la ventana.
            unsafe {
                UnregisterClassW(OSD_CLASS_UTF16.as_ptr(), hinstance);
            }
            return Self {
                hwnd: ptr::null_mut(),
                hinstance,
                class_registered: false,
            };
        }

        Self {
            hwnd,
            hinstance,
            class_registered,
        }
    }

    /// Muestra el indicador OSD centrado en la parte inferior del monitor bajo el cursor.
    /// `active == true` dibuja el punto azul (`#2D8CFF`); `false` dibuja el punto gris (`#8C8C8C`).
    pub fn show(&mut self, label: &str, active: bool) {
        if self.hwnd.is_null() {
            return;
        }

        let cursor = dpi::cursor_position().unwrap_or_default();
        let Ok(monitor) = dpi::monitor_metrics_at(cursor) else {
            return;
        };
        let dpi_x = monitor.dpi_x.clamp(72, 384);
        let scale = |px: f32| -> i32 { (px * (dpi_x as f32) / 96.0).round() as i32 };

        // SAFETY: `GetDC(null)` devuelve el DC de pantalla y se libera con `ReleaseDC` antes de retornar.
        let screen_dc = unsafe { GetDC(ptr::null_mut()) };
        if screen_dc.is_null() {
            return;
        }

        // SAFETY: DCs compatibles y fuente se destruyen determinísticamente al final de este método.
        unsafe {
            let main_dc = CreateCompatibleDC(screen_dc);
            let scratch_dc = CreateCompatibleDC(screen_dc);

            let font_face: Vec<u16> = "Segoe UI"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let font_h = compute_font_height(dpi_x);
            let font = CreateFontW(
                font_h,
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                ANTIALIASED_QUALITY as u32,
                DEFAULT_PITCH as u32,
                font_face.as_ptr(),
            );

            let label_w: Vec<u16> = label.encode_utf16().collect();
            let mut measured_text_w = 0;
            if !scratch_dc.is_null() {
                let old_font = if !font.is_null() {
                    SelectObject(scratch_dc, font)
                } else {
                    ptr::null_mut()
                };
                let mut text_sz = SIZE { cx: 0, cy: 0 };
                if GetTextExtentPoint32W(
                    scratch_dc,
                    label_w.as_ptr(),
                    label_w.len() as i32,
                    &mut text_sz,
                ) != 0
                {
                    measured_text_w = text_sz.cx;
                }
                if !font.is_null() {
                    SelectObject(scratch_dc, old_font);
                }
            }

            let metrics = compute_osd_metrics(dpi_x, measured_text_w);
            let w = metrics.w.max(1);
            let h = metrics.h.max(1);
            let radius = metrics.radius;

            let work_w = monitor.work_rect.width();
            let work_h = monitor.work_rect.height();
            let margin_bottom = ((work_h as f32) * 0.10).round() as i32;
            let offset_y = margin_bottom.max(scale(48.0));

            let dst_x = monitor.work_rect.left + (work_w - w) / 2;
            let dst_y = monitor.work_rect.bottom - h - offset_y;

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: (w as u32).saturating_mul(h as u32).saturating_mul(4),
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [RGBQUAD {
                    rgbBlue: 0,
                    rgbGreen: 0,
                    rgbRed: 0,
                    rgbReserved: 0,
                }],
            };

            let mut main_bits: *mut c_void = ptr::null_mut();
            let main_bmp = CreateDIBSection(
                screen_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut main_bits,
                ptr::null_mut(),
                0,
            );
            let mut scratch_bits: *mut c_void = ptr::null_mut();
            let scratch_bmp = CreateDIBSection(
                screen_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut scratch_bits,
                ptr::null_mut(),
                0,
            );

            let mut rendered = false;
            if !main_dc.is_null()
                && !scratch_dc.is_null()
                && !main_bmp.is_null()
                && !scratch_bmp.is_null()
                && !main_bits.is_null()
                && !scratch_bits.is_null()
            {
                let old_main = SelectObject(main_dc, main_bmp);
                let old_scratch = SelectObject(scratch_dc, scratch_bmp);

                let byte_len = (w as usize) * (h as usize) * 4;
                let main_px = std::slice::from_raw_parts_mut(main_bits as *mut u8, byte_len);
                let scratch_px = std::slice::from_raw_parts_mut(scratch_bits as *mut u8, byte_len);
                scratch_px.fill(0);

                // 1. Fondo pill oscuro redondeado (#181818) + borde sutil (#3F3F3F) + punto de estado
                let half_w = (w as f32) * 0.5;
                let half_h = (h as f32) * 0.5;
                let dot_cx = metrics.dot_cx;
                let dot_cy = half_h;
                let dot_r = metrics.dot_r;
                let border_px = metrics.border_px;
                let (dot_r_col, dot_g_col, dot_b_col) = if active {
                    (45.0_f32, 140.0_f32, 255.0_f32) // #2D8CFF (Activo)
                } else {
                    (140.0_f32, 140.0_f32, 140.0_f32) // #8C8C8C (Pausado)
                };

                for y in 0..h {
                    let py = (y as f32) + 0.5;
                    for x in 0..w {
                        let px = (x as f32) + 0.5;
                        let d = rounded_rect_sdf(
                            px - half_w,
                            py - half_h,
                            half_w - 0.5,
                            half_h - 0.5,
                            radius,
                        );
                        let cov = (0.5 - d).clamp(0.0, 1.0);
                        let idx = ((y * w + x) * 4) as usize;

                        if cov <= 0.0 {
                            main_px[idx] = 0;
                            main_px[idx + 1] = 0;
                            main_px[idx + 2] = 0;
                            main_px[idx + 3] = 0;
                            continue;
                        }

                        // Borde sutil escalado por DPI
                        let border_cov = if d > -border_px {
                            (d + border_px).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };

                        let mut r_col = 24.0 * (1.0 - border_cov) + 63.0 * border_cov;
                        let mut g_col = 24.0 * (1.0 - border_cov) + 63.0 * border_cov;
                        let mut b_col = 24.0 * (1.0 - border_cov) + 63.0 * border_cov;

                        // Punto indicador circular con antialiasing
                        let dx = px - dot_cx;
                        let dy = py - dot_cy;
                        let dist_dot = (dx * dx + dy * dy).sqrt();
                        let dot_cov = (dot_r + 0.5 - dist_dot).clamp(0.0, 1.0);
                        if dot_cov > 0.0 {
                            r_col = r_col * (1.0 - dot_cov) + dot_r_col * dot_cov;
                            g_col = g_col * (1.0 - dot_cov) + dot_g_col * dot_cov;
                            b_col = b_col * (1.0 - dot_cov) + dot_b_col * dot_cov;
                        }

                        let a = (cov * 255.0).round().clamp(0.0, 255.0);
                        let af = a / 255.0;
                        main_px[idx] = (b_col * af).round().clamp(0.0, 255.0) as u8;
                        main_px[idx + 1] = (g_col * af).round().clamp(0.0, 255.0) as u8;
                        main_px[idx + 2] = (r_col * af).round().clamp(0.0, 255.0) as u8;
                        main_px[idx + 3] = a as u8;
                    }
                }

                // 2. Renderizar texto blanco en DIB auxiliar con ANTIALIASED_QUALITY
                let old_font = if !font.is_null() {
                    SelectObject(scratch_dc, font)
                } else {
                    ptr::null_mut()
                };

                SetBkMode(scratch_dc, TRANSPARENT as i32);
                SetTextColor(scratch_dc, 0x00FF_FFFF);
                let mut rc = RECT {
                    left: metrics.text_left,
                    top: 0,
                    right: metrics.text_right,
                    bottom: h,
                };
                DrawTextW(
                    scratch_dc,
                    label_w.as_ptr(),
                    label_w.len() as i32,
                    &mut rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                if !font.is_null() {
                    SelectObject(scratch_dc, old_font);
                }

                // 3. Componer texto #F5F5F5 preservando el canal alfa del pill
                for i in (0..main_px.len()).step_by(4) {
                    let t = scratch_px[i].max(scratch_px[i + 1]).max(scratch_px[i + 2]);
                    if t > 0 && main_px[i + 3] > 0 {
                        let tf = (t as f32) / 255.0;
                        let dst_a = (main_px[i + 3] as f32) / 255.0;
                        let txt = 245.0 * dst_a;
                        main_px[i] = ((main_px[i] as f32) * (1.0 - tf) + txt * tf)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        main_px[i + 1] = ((main_px[i + 1] as f32) * (1.0 - tf) + txt * tf)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        main_px[i + 2] = ((main_px[i + 2] as f32) * (1.0 - tf) + txt * tf)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                    }
                }

                // 4. Presentar con UpdateLayeredWindow
                let pt_dst = POINT { x: dst_x, y: dst_y };
                let pt_src = POINT { x: 0, y: 0 };
                let sz = SIZE { cx: w, cy: h };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: MAX_ALPHA,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    self.hwnd, screen_dc, &pt_dst, &sz, main_dc, &pt_src, 0, &blend, ULW_ALPHA,
                );
                rendered = true;

                SelectObject(scratch_dc, old_scratch);
                SelectObject(main_dc, old_main);
            }

            if !font.is_null() {
                DeleteObject(font);
            }
            if !scratch_bmp.is_null() {
                DeleteObject(scratch_bmp);
            }
            if !main_bmp.is_null() {
                DeleteObject(main_bmp);
            }
            if !scratch_dc.is_null() {
                DeleteDC(scratch_dc);
            }
            if !main_dc.is_null() {
                DeleteDC(main_dc);
            }
            ReleaseDC(ptr::null_mut(), screen_dc);

            if !rendered {
                return;
            }

            let state_ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut OsdState;
            let was_visible = if !state_ptr.is_null() {
                let prev = (*state_ptr).visible;
                (*state_ptr).alpha = MAX_ALPHA;
                (*state_ptr).fading = false;
                (*state_ptr).visible = true;
                prev
            } else {
                false
            };

            if !was_visible {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );

            KillTimer(self.hwnd, TIMER_OSD_FADE);
            KillTimer(self.hwnd, TIMER_OSD_HOLD);
            SetTimer(self.hwnd, TIMER_OSD_HOLD, HOLD_MS, None);
        }
    }

    /// Oculta inmediatamente el OSD y cancela cualquier temporizador activo.
    pub fn hide(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        // SAFETY: `self.hwnd` pertenece a este hilo UI y `OsdState` vive hasta `WM_NCDESTROY`.
        unsafe {
            KillTimer(self.hwnd, TIMER_OSD_HOLD);
            KillTimer(self.hwnd, TIMER_OSD_FADE);
            let state_ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut OsdState;
            if !state_ptr.is_null() {
                (*state_ptr).alpha = 0;
                (*state_ptr).fading = false;
                (*state_ptr).visible = false;
            }
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for OsdWindow {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            // SAFETY: Detiene temporizadores y destruye la ventana en el mismo hilo UI.
            unsafe {
                KillTimer(self.hwnd, TIMER_OSD_HOLD);
                KillTimer(self.hwnd, TIMER_OSD_FADE);
                DestroyWindow(self.hwnd);
            }
            self.hwnd = ptr::null_mut();
        }
        if self.class_registered {
            // SAFETY: Desregistra la clase solo si esta instancia la registró.
            unsafe {
                UnregisterClassW(OSD_CLASS_UTF16.as_ptr(), self.hinstance);
            }
            self.class_registered = false;
        }
    }
}

fn rounded_rect_sdf(px: f32, py: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let qx = px.abs() - (half_w - radius);
    let qy = py.abs() - (half_h - radius);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    let outside = (ox * ox + oy * oy).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - radius
}

unsafe extern "system" fn osd_wnd_proc(
    hwnd: HWND,
    msg: u32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` contiene `0` o un `*mut OsdState` válido hasta `WM_NCDESTROY`.
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OsdState;

    match msg {
        WM_TIMER => {
            if !state_ptr.is_null() {
                // SAFETY: `osd_wnd_proc` se ejecuta exclusivamente en el hilo UI.
                let state = unsafe { &mut *state_ptr };
                if w_param == TIMER_OSD_HOLD {
                    unsafe {
                        KillTimer(hwnd, TIMER_OSD_HOLD);
                        state.fading = true;
                        SetTimer(hwnd, TIMER_OSD_FADE, FADE_TICK_MS, None);
                    }
                } else if w_param == TIMER_OSD_FADE && state.fading {
                    if state.alpha <= FADE_STEP {
                        state.alpha = 0;
                        state.fading = false;
                        state.visible = false;
                        unsafe {
                            KillTimer(hwnd, TIMER_OSD_FADE);
                            ShowWindow(hwnd, SW_HIDE);
                        }
                    } else {
                        state.alpha -= FADE_STEP;
                        let blend = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: state.alpha,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        unsafe {
                            let _ = UpdateLayeredWindow(
                                hwnd,
                                ptr::null_mut(),
                                ptr::null(),
                                ptr::null(),
                                ptr::null_mut(),
                                ptr::null(),
                                0,
                                &blend,
                                ULW_ALPHA,
                            );
                        }
                    }
                }
            }
            return 0;
        }
        WM_DESTROY => {
            // SAFETY: Cancela temporizadores antes de finalizar la destrucción.
            unsafe {
                KillTimer(hwnd, TIMER_OSD_HOLD);
                KillTimer(hwnd, TIMER_OSD_FADE);
            }
            return 0;
        }
        WM_NCDESTROY => {
            // SAFETY: Desvincula y libera `Box<OsdState>` exactamente una vez.
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut OsdState;
            if !ptr.is_null() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

    #[test]
    fn metrics_scale_150_percent_at_96_and_144_dpi() {
        let m96 = compute_osd_metrics(96, 110);
        assert_eq!(m96.w, 228);
        assert_eq!(m96.h, 63);
        assert_eq!(m96.text_left, 51);
        assert_eq!(m96.text_right, 228 - 21);
        assert!((m96.radius - 18.0).abs() < 0.01);
        assert!((m96.dot_r - 6.75).abs() < 0.01);
        assert_eq!(m96.font_height, -21);

        let m144 = compute_osd_metrics(144, 165);
        assert_eq!(m144.w, 342);
        assert_eq!(m144.h, 95);
        assert!((m144.radius - 27.0).abs() < 0.01);
        assert!((m144.border_px - 2.25).abs() < 0.01);
    }

    #[test]
    fn metrics_expand_width_for_long_labels_without_clipping() {
        let long_text_w = 180;
        let m = compute_osd_metrics(96, long_text_w);
        assert!(m.w > 228);
        assert!(m.text_right - m.text_left >= long_text_w + 28);
    }

    #[test]
    fn osd_window_raii_lifecycle() {
        // SAFETY: `GetModuleHandleW(null)` devuelve el módulo del proceso de pruebas.
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let mut osd = OsdWindow::new(hinstance);
        assert!(!osd.hwnd.is_null());
        osd.show("DualZoom Activo", true);
        osd.show("DualZoom Pausado", false);
        osd.hide();
        drop(osd);
    }
}
