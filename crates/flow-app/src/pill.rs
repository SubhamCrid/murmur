use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use flow_core::BarDockEdge;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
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
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, HWND_TOPMOST, MA_NOACTIVATE,
    RegisterClassW, SPI_GETWORKAREA, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, SystemParametersInfoW,
    ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ENDSESSION,
    WM_MOUSEACTIVATE, WM_QUERYENDSESSION, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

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

static OS_SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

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
        OS_SHUTDOWN_REQUESTED.store(false, Ordering::SeqCst);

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
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW,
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

            let mut pill = Self {
                hwnd,
                visible: false,
                excluded_from_capture: false,
                font,
                smooth_bars: [0.1; 9],
                started_at: Instant::now(),
                last_dpi: dpi,
                last_monitor_rect: work,
            };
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

    pub fn poll_os_shutdown(&self) -> bool {
        OS_SHUTDOWN_REQUESTED.load(Ordering::SeqCst)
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

        let mut pixmap = Pixmap::new(pw as u32, ph as u32).unwrap();
        let elapsed = self.started_at.elapsed().as_secs_f32();
        let text_draw = draw_capsule(
            &mut pixmap,
            self.font.as_ref(),
            scale,
            mode,
            &self.smooth_bars,
            text,
            edge,
            elapsed,
        );

        let mut bgra = pixmap.take();
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }

        if let Some(txt) = text_draw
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
            if !self.visible || monitor_changed {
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
) -> Option<TextDrawSpec> {
    let cw = pixmap.width() as f32;
    let ch = pixmap.height() as f32;

    if mode == PillMode::IdleDock {
        let w = 50.0 * scale;
        let h = 11.0 * scale;
        let x = (cw - w) * 0.5;
        let y = match edge {
            BarDockEdge::Top => 6.0 * scale,
            _ => ch - h - 6.0 * scale,
        };

        draw_shadow_and_capsule(pixmap, x, y, w, h, scale);

        let mut dot_paint = Paint::default();
        dot_paint.set_color(Color::from_rgba8(228, 228, 231, 130));
        dot_paint.anti_alias = true;
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let spacing = 5.2 * scale;
        for i in -2_i32..=2 {
            let dx = cx + (i as f32) * spacing;
            let bh = match i.abs() {
                0 => 4.2,
                1 => 3.2,
                _ => 2.2,
            } * scale;
            let bw = 2.0 * scale;
            if let Some(p) = rounded_rect_path(dx - bw * 0.5, cy - bh * 0.5, bw, bh, bw * 0.5) {
                pixmap.fill_path(&p, &dot_paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        return None;
    }

    let trimmed = text.trim();
    if matches!(mode, PillMode::Listening | PillMode::CommandListening) {
        let is_command = mode == PillMode::CommandListening;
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
                (Some(fitted), measured_dip.min(max_text_dip))
            } else {
                (None, 0.0)
            }
        } else {
            (None, 0.0)
        };

        let horiz_pad_dip = 14.0;
        let wave_block_dip = 8.0 * 4.4 + 2.1;
        let w_dip = if text_draw_str.is_some() {
            (horiz_pad_dip + wave_block_dip + 10.0 + text_w_dip + horiz_pad_dip)
                .clamp(108.0, 340.0)
        } else {
            76.0
        };
        let h_dip = 32.0;
        let w = w_dip * scale;
        let h = h_dip * scale;
        let x = (cw - w) * 0.5;
        let y = match edge {
            BarDockEdge::Top => 6.0 * scale,
            _ => ch - h - 6.0 * scale,
        };
        let cy = y + h * 0.5;

        draw_shadow_and_capsule(pixmap, x, y, w, h, scale);

        let wave_start_x = if text_draw_str.is_some() {
            x + horiz_pad_dip * scale
        } else {
            x + (w - wave_block_dip * scale) * 0.5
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

        return text_draw_str.map(|content| TextDrawSpec {
            content,
            x: wave_start_x + (wave_block_dip + 10.0) * scale,
            y: cy,
            size_px: 12.2 * scale,
            color: if is_command {
                [167, 243, 208]
            } else {
                [232, 232, 236]
            },
        });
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
        draw_shadow_and_capsule(pixmap, x, y, w, h, scale);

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

        return if is_ai {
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
    draw_shadow_and_capsule(pixmap, x, y, w, h, scale);

    if let Some(dot) = PathBuilder::from_circle(x + 14.0 * scale, cy, 3.2 * scale) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(248, 113, 113, 240));
        p.anti_alias = true;
        pixmap.fill_path(&dot, &p, FillRule::Winding, Transform::identity(), None);
    }

    Some(TextDrawSpec {
        content: fitted,
        x: x + 23.0 * scale,
        y: cy,
        size_px: 12.0 * scale,
        color: [228, 228, 231],
    })
}

fn draw_shadow_and_capsule(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scale: f32,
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
        border.set_color(Color::from_rgba8(255, 255, 255, 34));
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

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn pill_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                OS_SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
