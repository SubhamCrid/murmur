use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::Mutex;
use std::time::Instant;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use flow_core::{BarDockEdge, BarVisibility};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ReleaseDC,
    SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TRACKMOUSEEVENT, TME_LEAVE, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, GetWindowRect, HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW, MA_NOACTIVATE,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, RegisterClassW, SPI_GETWORKAREA, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetCursor, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, SystemParametersInfoW, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu, ULW_ALPHA, UpdateLayeredWindow,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ENDSESSION, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::PCWSTR;

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

const CANVAS_W_DIP: f32 = 420.0;
const CANVAS_H_DIP: f32 = 66.0;
const EDGE_MARGIN_DIP: i32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillMode {
    Hidden,
    IdleDock,
    Listening,
    CommandListening,
    Refining,
    RefiningAi,
    Notice,
}

#[derive(Debug, Clone)]
pub enum PillAction {
    ToggleDictation,
    CancelDictation,
    ConfirmDictation,
    DraggedToEdge(BarDockEdge),
    OpenHub,
    SnoozeOneHour,
    SetVisibility(BarVisibility),
    TogglePause,
    Quit,
}

#[derive(Debug, Clone, Copy, Default)]
struct HitRect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl HitRect {
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }
}

#[derive(Default)]
struct SharedInteraction {
    actions: VecDeque<PillAction>,
    cancel_rect: HitRect,
    confirm_rect: HitRect,
    body_rect: HitRect,
    hover_x: f32,
    hover_y: f32,
    hovered: bool,
    tracking_leave: bool,
    dragging: bool,
    moved_during_drag: bool,
    drag_start_screen: POINT,
    win_start_origin: POINT,
    dock_edge: BarDockEdge,
    visibility: BarVisibility,
    paused: bool,
    dictating: bool,
    context_menu_open: bool,
    os_shutdown_requested: bool,
}

static INTERACTION: Mutex<Option<SharedInteraction>> = Mutex::new(None);

fn lock_interaction() -> std::sync::MutexGuard<'static, Option<SharedInteraction>> {
    INTERACTION.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct FloatingPill {
    hwnd: HWND,
    visible: bool,
    excluded_from_capture: bool,
    font: Option<FontArc>,
    smooth_bars: [f32; 9],
    started_at: Instant,
    last_dpi: u32,
    last_monitor_rect: RECT,
}

impl FloatingPill {
    pub fn new(exclude_from_capture: bool) -> Result<Self, String> {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        *lock_interaction() = Some(SharedInteraction::default());

        let font = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf")
            .ok()
            .and_then(|bytes| FontArc::try_from_vec(bytes).ok());

        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)
                .map_err(|e| e.to_string())?
                .into();
            let class_name = to_wide("MurmurFloatingBarClass");

            let wc = WNDCLASSW {
                lpfnWndProc: Some(pill_wnd_proc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let (work, dpi) = active_monitor_work_and_dpi();
            let scale = (dpi as f32 / 96.0).clamp(1.0, 3.0);
            let pw = (CANVAS_W_DIP * scale).round() as i32;
            let ph = (CANVAS_H_DIP * scale).round() as i32;
            let (x, y) = compute_dock_pos(work, pw, ph, BarDockEdge::Bottom, scale);

            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                x,
                y,
                pw,
                ph,
                None,
                None,
                hinst,
                None,
            )
            .map_err(|e| e.to_string())?;

            let pill = Self {
                hwnd,
                visible: false,
                excluded_from_capture: false,
                font,
                smooth_bars: [0.1; 9],
                started_at: Instant::now(),
                last_dpi: dpi,
                last_monitor_rect: work,
            };
            let mut pill = pill;
            pill.set_capture_exclusion(exclude_from_capture);
            Ok(pill)
        }
    }

    pub fn set_capture_exclusion(&mut self, exclude: bool) {
        if self.excluded_from_capture == exclude {
            return;
        }
        self.excluded_from_capture = exclude;
        unsafe {
            let affinity = if exclude {
                WDA_EXCLUDEFROMCAPTURE
            } else {
                WDA_NONE
            };
            let _ = SetWindowDisplayAffinity(self.hwnd, affinity);
        }
    }

    pub fn sync_menu_state(&self, edge: BarDockEdge, vis: BarVisibility, paused: bool, dictating: bool) {
        if let Some(st) = lock_interaction().as_mut() {
            st.dock_edge = edge;
            st.visibility = vis;
            st.paused = paused;
            st.dictating = dictating;
        }
    }

    pub fn poll_actions(&self) -> Vec<PillAction> {
        let mut out = Vec::new();
        if let Some(st) = lock_interaction().as_mut() {
            while let Some(a) = st.actions.pop_front() {
                out.push(a);
            }
        }
        out
    }

    pub fn poll_os_shutdown(&self) -> bool {
        let guard = lock_interaction();
        guard.as_ref().is_some_and(|st| st.os_shutdown_requested)
    }

    pub fn hide(&mut self) {
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }

    pub fn render(&mut self, mode: PillMode, bars: &[f32; 12], text: &str, edge: BarDockEdge) {
        if mode == PillMode::Hidden {
            self.hide();
            return;
        }

        let (work, dpi) = active_monitor_work_and_dpi();
        let scale = (dpi as f32 / 96.0).clamp(1.0, 3.0);
        let pw = (CANVAS_W_DIP * scale).round() as i32;
        let ph = (CANVAS_H_DIP * scale).round() as i32;

        for (i, out_b) in self.smooth_bars.iter_mut().enumerate() {
            let src_idx = (i * 12) / 9;
            let target = bars[src_idx].clamp(0.0, 1.0);
            let alpha = if target > *out_b { 0.45 } else { 0.22 };
            *out_b = *out_b * (1.0 - alpha) + target * alpha;
        }

        let (hovered, hover_x, hover_y, is_dragging) = {
            let st_guard = lock_interaction();
            if let Some(st) = st_guard.as_ref() {
                (st.hovered, st.hover_x, st.hover_y, st.dragging)
            } else {
                (false, 0.0, 0.0, false)
            }
        };

        let mut pixmap = Pixmap::new(pw as u32, ph as u32).unwrap();
        let elapsed = self.started_at.elapsed().as_secs_f32();
        let layout = draw_capsule(
            &mut pixmap,
            self.font.as_ref(),
            scale,
            mode,
            &self.smooth_bars,
            text,
            edge,
            elapsed,
            hovered,
            hover_x,
            hover_y,
        );

        if let Some(st) = lock_interaction().as_mut() {
            st.cancel_rect = layout.cancel_rect;
            st.confirm_rect = layout.confirm_rect;
            st.body_rect = layout.body_rect;
        }

        let mut bgra = pixmap.take();
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }

        if let Some(txt) = layout.text_draw
            && let Some(font) = &self.font
        {
            draw_crisp_text(
                &mut bgra,
                pw,
                ph,
                font,
                &txt.content,
                txt.x,
                txt.y,
                txt.size_px,
                txt.color,
            );
        }

        unsafe {
            let monitor_changed = work.left != self.last_monitor_rect.left
                || work.top != self.last_monitor_rect.top
                || dpi != self.last_dpi;
            if (!self.visible || monitor_changed) && !is_dragging {
                self.last_dpi = dpi;
                self.last_monitor_rect = work;
                let (x, y) = compute_dock_pos(work, pw, ph, edge, scale);
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, pw, ph, SWP_NOACTIVATE);
            }
            update_layered_bgra(self.hwnd, pw, ph, &bgra);
            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                self.visible = true;
            }
        }
    }
}

impl Drop for FloatingPill {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

struct TextDrawSpec {
    content: String,
    x: f32,
    y: f32,
    size_px: f32,
    color: [u8; 3],
}

struct CapsuleLayout {
    cancel_rect: HitRect,
    confirm_rect: HitRect,
    body_rect: HitRect,
    text_draw: Option<TextDrawSpec>,
}

#[allow(clippy::too_many_arguments)]
fn draw_capsule(
    pixmap: &mut Pixmap,
    font: Option<&FontArc>,
    scale: f32,
    mode: PillMode,
    bars: &[f32; 9],
    text: &str,
    edge: BarDockEdge,
    elapsed: f32,
    hovered: bool,
    hover_x: f32,
    hover_y: f32,
) -> CapsuleLayout {
    let cw = pixmap.width() as f32;
    let ch = pixmap.height() as f32;

    if mode == PillMode::IdleDock {
        let (w_dip, h_dip) = if hovered { (60.0, 15.0) } else { (50.0, 11.0) };
        let w = w_dip * scale;
        let h = h_dip * scale;
        let x = (cw - w) * 0.5;
        let y = match edge {
            BarDockEdge::Top => 6.0 * scale,
            _ => ch - h - 6.0 * scale,
        };

        draw_shadow_and_capsule(pixmap, x, y, w, h, scale, hovered);

        let mut dot_paint = Paint::default();
        dot_paint.set_color(Color::from_rgba8(228, 228, 231, if hovered { 225 } else { 130 }));
        dot_paint.anti_alias = true;
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let spacing = if hovered { 6.5 } else { 5.2 } * scale;
        for i in -2_i32..=2 {
            let dx = cx + (i as f32) * spacing;
            let bh = match (i.abs(), hovered) {
                (0, true) => 6.5,
                (0, false) => 4.2,
                (1, true) => 4.8,
                (1, false) => 3.2,
                (_, true) => 3.2,
                (_, false) => 2.2,
            } * scale;
            let bw = 2.0 * scale;
            if let Some(p) = rounded_rect_path(dx - bw * 0.5, cy - bh * 0.5, bw, bh, bw * 0.5) {
                pixmap.fill_path(&p, &dot_paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        return CapsuleLayout {
            cancel_rect: HitRect::default(),
            confirm_rect: HitRect::default(),
            body_rect: HitRect {
                x0: x,
                y0: y,
                x1: x + w,
                y1: y + h,
            },
            text_draw: None,
        };
    }

    let trimmed = text.trim();
    if matches!(mode, PillMode::Listening | PillMode::CommandListening) {
        let is_command = mode == PillMode::CommandListening;
        let wave_w_dip = 44.0;
        let btn_area_dip = 62.0;
        let max_text_dip = 230.0;
        let display_preview = if is_command && trimmed.is_empty() {
            "Command..."
        } else {
            trimmed
        };

        let (text_draw_str, text_w_dip) = if !display_preview.is_empty() {
            if let Some(f) = font {
                let px_size = 12.2 * scale;
                let fitted = fit_tail_text(f, display_preview, px_size, max_text_dip * scale);
                let measured_dip = measure_text_width(f, &fitted, px_size) / scale;
                (Some(fitted), (measured_dip + 14.0).min(max_text_dip + 14.0))
            } else {
                (None, 0.0)
            }
        } else {
            (None, 0.0)
        };

        let w_dip = (btn_area_dip + wave_w_dip + text_w_dip).clamp(118.0, 384.0);
        let h_dip = 32.0;
        let w = w_dip * scale;
        let h = h_dip * scale;
        let x = (cw - w) * 0.5;
        let y = match edge {
            BarDockEdge::Top => 6.0 * scale,
            _ => ch - h - 6.0 * scale,
        };
        let cy = y + h * 0.5;

        draw_shadow_and_capsule(pixmap, x, y, w, h, scale, hovered);

        let btn_r = 10.0 * scale;
        let cancel_cx = x + 16.0 * scale;
        let confirm_cx = x + w - 16.0 * scale;

        let cancel_rect = HitRect {
            x0: cancel_cx - btn_r,
            y0: cy - btn_r,
            x1: cancel_cx + btn_r,
            y1: cy + btn_r,
        };
        let confirm_rect = HitRect {
            x0: confirm_cx - btn_r,
            y0: cy - btn_r,
            x1: confirm_cx + btn_r,
            y1: cy + btn_r,
        };

        let cancel_hover = hovered && cancel_rect.contains(hover_x, hover_y);
        let confirm_hover = hovered && confirm_rect.contains(hover_x, hover_y);

        draw_circle_button(
            pixmap,
            cancel_cx,
            cy,
            btn_r,
            if cancel_hover { 46 } else { 20 },
        );
        draw_cross_icon(pixmap, cancel_cx, cy, 3.3 * scale, scale, cancel_hover);

        draw_circle_button(
            pixmap,
            confirm_cx,
            cy,
            btn_r,
            if confirm_hover { 58 } else { 30 },
        );
        draw_check_icon(pixmap, confirm_cx, cy, scale, confirm_hover);

        let wave_start_x = if text_draw_str.is_some() {
            x + 34.0 * scale
        } else {
            x + (w - 9.0 * 4.4 * scale) * 0.5 + 1.0 * scale
        };

        let mut bar_paint = Paint::default();
        if is_command {
            bar_paint.set_color(Color::from_rgba8(110, 231, 183, 245));
        } else {
            bar_paint.set_color(Color::from_rgba8(244, 244, 245, 242));
        }
        bar_paint.anti_alias = true;
        let bw = 2.1 * scale;
        let step = 4.4 * scale;
        for (i, &amp) in bars.iter().enumerate() {
            let env = 1.0 - (((i as f32) - 4.0).abs() / 5.2);
            let idle_wave = 0.08 + 0.06 * ((elapsed * 4.2 + i as f32 * 0.65).sin() * 0.5 + 0.5);
            let level = amp.max(idle_wave);
            let bh = ((3.0 + level * 15.5 * env) * scale).clamp(3.0 * scale, 18.0 * scale);
            let bx = wave_start_x + (i as f32) * step;
            let by = cy - bh * 0.5;
            if let Some(path) = rounded_rect_path(bx, by, bw, bh, bw * 0.5) {
                pixmap.fill_path(&path, &bar_paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        let text_draw = text_draw_str.map(|content| TextDrawSpec {
            content,
            x: wave_start_x + 9.0 * step + 6.0 * scale,
            y: cy,
            size_px: 12.2 * scale,
            color: if is_command {
                [167, 243, 208]
            } else {
                [232, 232, 236]
            },
        });

        return CapsuleLayout {
            cancel_rect,
            confirm_rect,
            body_rect: HitRect {
                x0: x,
                y0: y,
                x1: x + w,
                y1: y + h,
            },
            text_draw,
        };
    }

    if matches!(mode, PillMode::Refining | PillMode::RefiningAi) {
        let is_ai = mode == PillMode::RefiningAi;
        let w = (if is_ai { 132.0 } else { 104.0 }) * scale;
        let h = 32.0 * scale;
        let x = (cw - w) * 0.5;
        let y = match edge {
            BarDockEdge::Top => 6.0 * scale,
            _ => ch - h - 6.0 * scale,
        };
        let cy = y + h * 0.5;
        draw_shadow_and_capsule(pixmap, x, y, w, h, scale, false);

        let cx = if is_ai { x + 32.0 * scale } else { x + w * 0.5 };
        for i in -1_i32..=1 {
            let phase = ((elapsed * 5.0 - (i as f32) * 0.8).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            let alpha = (95.0 + phase * 155.0) as u8;
            let r = (2.1 + phase * 0.9) * scale;
            if let Some(dot) = PathBuilder::from_circle(cx + (i as f32) * 10.0 * scale, cy, r) {
                let mut p = Paint::default();
                if is_ai {
                    p.set_color(Color::from_rgba8(110, 231, 183, alpha));
                } else {
                    p.set_color(Color::from_rgba8(244, 244, 245, alpha));
                }
                p.anti_alias = true;
                pixmap.fill_path(&dot, &p, FillRule::Winding, Transform::identity(), None);
            }
        }

        let text_draw = if is_ai {
            Some(TextDrawSpec {
                content: "Polishing".into(),
                x: x + 56.0 * scale,
                y: cy,
                size_px: 12.0 * scale,
                color: [167, 243, 208],
            })
        } else {
            None
        };

        return CapsuleLayout {
            cancel_rect: HitRect::default(),
            confirm_rect: HitRect::default(),
            body_rect: HitRect {
                x0: x,
                y0: y,
                x1: x + w,
                y1: y + h,
            },
            text_draw,
        };
    }

    // Notice capsule
    let msg = if trimmed.is_empty() { "Notice" } else { trimmed };
    let (fitted, msg_w_dip) = if let Some(f) = font {
        let px_size = 12.0 * scale;
        let fitted = fit_tail_text(f, msg, px_size, 290.0 * scale);
        let width_dip = measure_text_width(f, &fitted, px_size) / scale;
        (fitted, width_dip)
    } else {
        (msg.to_string(), 140.0)
    };
    let w = (msg_w_dip + 36.0).clamp(116.0, 340.0) * scale;
    let h = 32.0 * scale;
    let x = (cw - w) * 0.5;
    let y = match edge {
        BarDockEdge::Top => 6.0 * scale,
        _ => ch - h - 6.0 * scale,
    };
    let cy = y + h * 0.5;
    draw_shadow_and_capsule(pixmap, x, y, w, h, scale, false);

    if let Some(dot) = PathBuilder::from_circle(x + 14.0 * scale, cy, 3.2 * scale) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(248, 113, 113, 240));
        p.anti_alias = true;
        pixmap.fill_path(&dot, &p, FillRule::Winding, Transform::identity(), None);
    }

    CapsuleLayout {
        cancel_rect: HitRect::default(),
        confirm_rect: HitRect::default(),
        body_rect: HitRect {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        },
        text_draw: Some(TextDrawSpec {
            content: fitted,
            x: x + 23.0 * scale,
            y: cy,
            size_px: 12.0 * scale,
            color: [228, 228, 231],
        }),
    }
}

fn draw_shadow_and_capsule(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
    hovered: bool,
) {
    for (expand, y_off, alpha) in [
        (4.0 * scale, 2.5 * scale, 14),
        (2.2 * scale, 1.5 * scale, 24),
        (0.9 * scale, 0.8 * scale, 36),
    ] {
        let sr = (h + expand * 2.0) * 0.5;
        if let Some(sp) = rounded_rect_path(
            x - expand,
            y - expand + y_off,
            w + expand * 2.0,
            h + expand * 2.0,
            sr,
        ) {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(0, 0, 0, alpha));
            paint.anti_alias = true;
            pixmap.fill_path(&sp, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    if let Some(pill) = rounded_rect_path(x, y, w, h, h * 0.5) {
        let mut fill = Paint::default();
        fill.set_color(Color::from_rgba8(20, 20, 23, 238));
        fill.anti_alias = true;
        pixmap.fill_path(&pill, &fill, FillRule::Winding, Transform::identity(), None);

        let mut border = Paint::default();
        border.set_color(Color::from_rgba8(255, 255, 255, if hovered { 52 } else { 34 }));
        border.anti_alias = true;
        pixmap.stroke_path(
            &pill,
            &border,
            &Stroke {
                width: 1.0 * scale,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
}

fn draw_circle_button(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, alpha: u8) {
    if let Some(circle) = PathBuilder::from_circle(cx, cy, r) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(255, 255, 255, alpha));
        paint.anti_alias = true;
        pixmap.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_cross_icon(pixmap: &mut Pixmap, cx: f32, cy: f32, arm: f32, scale: f32, bright: bool) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - arm, cy - arm);
    pb.line_to(cx + arm, cy + arm);
    pb.move_to(cx + arm, cy - arm);
    pb.line_to(cx - arm, cy + arm);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(244, 244, 245, if bright { 255 } else { 190 }));
        paint.anti_alias = true;
        pixmap.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: 1.45 * scale,
                line_cap: LineCap::Round,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
}

fn draw_check_icon(pixmap: &mut Pixmap, cx: f32, cy: f32, scale: f32, bright: bool) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 3.6 * scale, cy + 0.2 * scale);
    pb.line_to(cx - 1.0 * scale, cy + 2.8 * scale);
    pb.line_to(cx + 3.8 * scale, cy - 2.6 * scale);
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(255, 255, 255, if bright { 255 } else { 220 }));
        paint.anti_alias = true;
        pixmap.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: 1.55 * scale,
                line_cap: LineCap::Round,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn measure_text_width(font: &FontArc, text: &str, size_px: f32) -> f32 {
    let scaled = font.as_scaled(PxScale::from(size_px));
    let mut prev = None;
    let mut width = 0.0;
    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            width += scaled.kern(p, gid);
        }
        width += scaled.h_advance(gid);
        prev = Some(gid);
    }
    width
}

fn fit_tail_text(font: &FontArc, text: &str, size_px: f32, max_width: f32) -> String {
    if measure_text_width(font, text, size_px) <= max_width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    for start in 1..chars.len() {
        let cand: String = std::iter::once('…').chain(chars[start..].iter().copied()).collect();
        if measure_text_width(font, &cand, size_px) <= max_width {
            return cand;
        }
    }
    "…".to_string()
}

#[allow(clippy::too_many_arguments)]
fn draw_crisp_text(
    bgra: &mut [u8],
    buf_w: i32,
    buf_h: i32,
    font: &FontArc,
    text: &str,
    start_x: f32,
    center_y: f32,
    size_px: f32,
    rgb: [u8; 3],
) {
    let scaled = font.as_scaled(PxScale::from(size_px));
    let baseline_y = center_y + (scaled.ascent() + scaled.descent()) * 0.48;
    let mut pen_x = start_x;
    let mut prev = None;

    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, gid);
        }
        let glyph = gid.with_scale_and_position(
            PxScale::from(size_px),
            ab_glyph::point(pen_x, baseline_y),
        );
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                if px < 0 || py < 0 || px >= buf_w || py >= buf_h {
                    return;
                }
                let a = (cov.clamp(0.0, 1.0) * 255.0) as u32;
                if a == 0 {
                    return;
                }
                let idx = ((py * buf_w + px) * 4) as usize;
                let inv = 255 - a;
                // Blend onto premultiplied BGRA buffer
                bgra[idx] = (((rgb[2] as u32 * a) + (bgra[idx] as u32 * inv)) / 255) as u8;
                bgra[idx + 1] = (((rgb[1] as u32 * a) + (bgra[idx + 1] as u32 * inv)) / 255) as u8;
                bgra[idx + 2] = (((rgb[0] as u32 * a) + (bgra[idx + 2] as u32 * inv)) / 255) as u8;
                bgra[idx + 3] = ((a + ((bgra[idx + 3] as u32 * inv) / 255)).min(255)) as u8;
            });
        }
        pen_x += scaled.h_advance(gid);
        prev = Some(gid);
    }
}

fn active_monitor_work_and_dpi() -> (RECT, u32) {
    unsafe {
        let mut cursor = POINT::default();
        if GetCursorPos(&mut cursor).is_ok() {
            let hmon = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                let mut dpi_x = 96u32;
                let mut dpi_y = 96u32;
                let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
                return (mi.rcWork, dpi_x.max(96));
            }
        }
        let mut work = RECT::default();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work as *mut _ as *mut _),
            Default::default(),
        );
        if ok.is_ok() {
            (work, 96)
        } else {
            (
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                },
                96,
            )
        }
    }
}

fn compute_dock_pos(work: RECT, pw: i32, ph: i32, edge: BarDockEdge, scale: f32) -> (i32, i32) {
    let margin = (EDGE_MARGIN_DIP as f32 * scale).round() as i32;
    let ww = work.right - work.left;
    let wh = work.bottom - work.top;
    match edge {
        BarDockEdge::Bottom => (work.left + (ww - pw) / 2, work.bottom - ph - margin),
        BarDockEdge::Top => (work.left + (ww - pw) / 2, work.top + margin),
        BarDockEdge::Left => (work.left + margin, work.top + (wh - ph) / 2),
        BarDockEdge::Right => (work.right - pw - margin, work.top + (wh - ph) / 2),
    }
}

fn nearest_edge(win_rect: RECT, work: RECT) -> BarDockEdge {
    let cx = (win_rect.left + win_rect.right) / 2;
    let cy = (win_rect.top + win_rect.bottom) / 2;
    let d_bottom = (work.bottom - cy).abs();
    let d_top = (cy - work.top).abs();
    let d_left = (cx - work.left).abs();
    let d_right = (work.right - cx).abs();
    let min_d = d_bottom.min(d_top).min(d_left).min(d_right);
    if min_d == d_top {
        BarDockEdge::Top
    } else if min_d == d_left {
        BarDockEdge::Left
    } else if min_d == d_right {
        BarDockEdge::Right
    } else {
        BarDockEdge::Bottom
    }
}

unsafe fn update_layered_bgra(hwnd: HWND, pw: i32, ph: i32, bgra: &[u8]) {
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: pw,
                biHeight: -ph,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits_ptr: *mut std::ffi::c_void = ptr::null_mut();
        if let Ok(dib) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) {
            if !bits_ptr.is_null() {
                ptr::copy_nonoverlapping(bgra.as_ptr(), bits_ptr as *mut u8, bgra.len());
            }
            let old = SelectObject(mem_dc, dib);
            let size = SIZE { cx: pw, cy: ph };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                screen_dc,
                None,
                Some(&size),
                mem_dc,
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(mem_dc, old);
            let _ = DeleteObject(dib);
        }
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let (vis, paused, dictating) = {
        let mut guard = lock_interaction();
        let Some(st) = guard.as_mut() else {
            return;
        };
        st.context_menu_open = true;
        (st.visibility, st.paused, st.dictating)
    };

    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);

        let dict_label = to_wide(if dictating { "Stop Dictation" } else { "Start Dictation" });
        let open_label = to_wide("Open Murmur");
        let snooze_label = to_wide("Hide for 1 hour");
        let while_label = to_wide("Only show while dictating");
        let dock_label = to_wide("Dock at screen edge");
        let pause_label = to_wide("Pause Hotkey");
        let quit_label = to_wide("Quit Murmur");

        let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(dict_label.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(open_label.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(snooze_label.as_ptr()));
        let _ = AppendMenuW(
            menu,
            MF_STRING | if vis == BarVisibility::WhileDictating { MF_CHECKED } else { MF_UNCHECKED },
            4,
            PCWSTR(while_label.as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING | if vis == BarVisibility::AlwaysDock { MF_CHECKED } else { MF_UNCHECKED },
            5,
            PCWSTR(dock_label.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING | if paused { MF_CHECKED } else { MF_UNCHECKED },
            6,
            PCWSTR(pause_label.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_STRING, 7, PCWSTR(quit_label.as_ptr()));

        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            cursor.x,
            cursor.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);

        let action = match cmd.0 {
            1 => Some(PillAction::ToggleDictation),
            2 => Some(PillAction::OpenHub),
            3 => Some(PillAction::SnoozeOneHour),
            4 => Some(PillAction::SetVisibility(BarVisibility::WhileDictating)),
            5 => Some(PillAction::SetVisibility(BarVisibility::AlwaysDock)),
            6 => Some(PillAction::TogglePause),
            7 => Some(PillAction::Quit),
            _ => None,
        };
        if let Some(st) = lock_interaction().as_mut() {
            st.context_menu_open = false;
            if let Some(a) = action {
                st.actions.push_back(a);
            }
        }
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn signed_lo_hi(lparam: LPARAM) -> (f32, f32) {
    let lx = (lparam.0 & 0xFFFF) as i16 as f32;
    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (lx, ly)
}

unsafe extern "system" fn pill_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            let over_interactive = {
                let guard = lock_interaction();
                guard.as_ref().is_some_and(|st| {
                    st.hovered
                        && (st.cancel_rect.contains(st.hover_x, st.hover_y)
                            || st.confirm_rect.contains(st.hover_x, st.hover_y)
                            || st.body_rect.contains(st.hover_x, st.hover_y))
                })
            };
            unsafe {
                let cursor = LoadCursorW(None, if over_interactive { IDC_HAND } else { IDC_ARROW });
                if let Ok(c) = cursor {
                    SetCursor(c);
                }
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let (lx, ly) = signed_lo_hi(lparam);
            let drag_move = {
                let mut guard = lock_interaction();
                let mut move_to = None;
                if let Some(st) = guard.as_mut() {
                    st.hover_x = lx;
                    st.hover_y = ly;
                    st.hovered = true;
                    if !st.tracking_leave {
                        st.tracking_leave = true;
                        unsafe {
                            let mut tme = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            let _ = TrackMouseEvent(&mut tme);
                        }
                    }
                    if st.dragging {
                        let mut cur = POINT::default();
                        if unsafe { GetCursorPos(&mut cur) }.is_ok() {
                            let dx = cur.x - st.drag_start_screen.x;
                            let dy = cur.y - st.drag_start_screen.y;
                            if dx.abs() >= 4 || dy.abs() >= 4 {
                                st.moved_during_drag = true;
                            }
                            if st.moved_during_drag {
                                move_to = Some((
                                    st.win_start_origin.x + dx,
                                    st.win_start_origin.y + dy,
                                ));
                            }
                        }
                    }
                }
                move_to
            };
            if let Some((nx, ny)) = drag_move {
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        nx,
                        ny,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            if let Some(st) = lock_interaction().as_mut() {
                st.hovered = false;
                st.tracking_leave = false;
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (lx, ly) = signed_lo_hi(lparam);
            let mut cur = POINT::default();
            let mut wr = RECT::default();
            unsafe {
                let _ = GetCursorPos(&mut cur);
                let _ = GetWindowRect(hwnd, &mut wr);
                SetCapture(hwnd);
            }
            if let Some(st) = lock_interaction().as_mut() {
                st.hover_x = lx;
                st.hover_y = ly;
                st.dragging = true;
                st.moved_during_drag = false;
                st.drag_start_screen = cur;
                st.win_start_origin = POINT {
                    x: wr.left,
                    y: wr.top,
                };
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            let (lx, ly) = signed_lo_hi(lparam);
            let mut wr = RECT::default();
            let _ = unsafe { GetWindowRect(hwnd, &mut wr) };
            let (work, _) = active_monitor_work_and_dpi();

            if let Some(st) = lock_interaction().as_mut() {
                let was_drag = st.dragging && st.moved_during_drag;
                st.dragging = false;
                st.moved_during_drag = false;
                if was_drag {
                    let edge = nearest_edge(wr, work);
                    st.dock_edge = edge;
                    st.actions.push_back(PillAction::DraggedToEdge(edge));
                } else if st.cancel_rect.contains(lx, ly) {
                    st.actions.push_back(PillAction::CancelDictation);
                } else if st.confirm_rect.contains(lx, ly) {
                    st.actions.push_back(PillAction::ConfirmDictation);
                } else if st.body_rect.contains(lx, ly) {
                    st.actions.push_back(PillAction::ToggleDictation);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            unsafe {
                show_context_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0
                && let Some(st) = lock_interaction().as_mut()
            {
                st.os_shutdown_requested = true;
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
