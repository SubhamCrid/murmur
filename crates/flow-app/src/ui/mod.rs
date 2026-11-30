pub mod app;
pub mod onboarding;
pub mod theme;

use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};

pub fn run_ui() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 740.0])
            .with_min_inner_size([860.0, 580.0])
            .with_active(true)
            .with_title("Murmur")
            .with_icon(std::sync::Arc::new(build_app_icon())),
        ..Default::default()
    };

    eframe::run_native(
        "Murmur",
        options,
        Box::new(|cc| Ok(Box::new(app::MurmurHub::new(cc)))),
    )
}

fn build_app_icon() -> egui::IconData {
    let size = 32u32;
    let mut pixmap = Pixmap::new(size, size).unwrap();

    let mut pb = PathBuilder::new();
    let r = 8.0;
    pb.move_to(r, 1.0);
    pb.line_to(31.0 - r, 1.0);
    pb.quad_to(31.0, 1.0, 31.0, 1.0 + r);
    pb.line_to(31.0, 31.0 - r);
    pb.quad_to(31.0, 31.0, 31.0 - r, 31.0);
    pb.line_to(r, 31.0);
    pb.quad_to(1.0, 31.0, 1.0, 31.0 - r);
    pb.line_to(1.0, 1.0 + r);
    pb.quad_to(1.0, 1.0, r, 1.0);
    pb.close();

    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(24, 24, 30, 255));
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    let mut bar_paint = Paint::default();
    bar_paint.set_color(Color::from_rgba8(244, 244, 245, 255));
    bar_paint.anti_alias = true;
    for (x, y, h) in [
        (7.0, 12.0, 8.0),
        (12.0, 7.0, 18.0),
        (17.0, 10.0, 12.0),
        (22.0, 13.0, 6.0),
    ] {
        if let Some(rect) = Rect::from_xywh(x, y, 3.0, h) {
            pixmap.fill_rect(rect, &bar_paint, Transform::identity(), None);
        }
    }

    egui::IconData {
        rgba: pixmap.take(),
        width: size,
        height: size,
    }
}
