use flow_core::{BarVisibility, DictationMode, RamPolicy};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayVisualState {
    Idle,
    Listening,
    Refining,
    Paused,
}

#[derive(Debug, Clone)]
pub enum TrayAction {
    OpenDashboard,
    SetMode(DictationMode),
    SetRamPolicy(RamPolicy),
    SetBarVisibility(BarVisibility),
    TogglePause,
    CheckForUpdates,
    InstallUpdate,
    Quit,
}

pub struct TrayController {
    tray: TrayIcon,
    open_id: MenuId,
    mode_smart: CheckMenuItem,
    mode_raw: CheckMenuItem,
    bar_while: CheckMenuItem,
    bar_dock: CheckMenuItem,
    ram_hybrid: CheckMenuItem,
    ram_ultra: CheckMenuItem,
    ram_warm: CheckMenuItem,
    pause_item: CheckMenuItem,
    update_item: MenuItem,
    update_action: TrayUpdateClickAction,
    quit_id: MenuId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayUpdateClickAction {
    Check,
    OpenDashboard,
    Install,
}

impl TrayController {
    pub fn new(
        mode: DictationMode,
        ram: RamPolicy,
        bar_visibility: BarVisibility,
        paused: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        drain_tray_channels();
        let menu = Menu::new();
        let open_item = MenuItem::new("Open Murmur", true, None);
        let open_id = open_item.id().clone();

        let mode_smart = CheckMenuItem::new(
            "Smart Mode (Cleanup + Tone)",
            true,
            mode == DictationMode::Smart,
            None,
        );
        let mode_raw = CheckMenuItem::new("Raw Mode (Minimal)", true, mode == DictationMode::Raw, None);
        let mode_sub = Submenu::with_items("Dictation Mode", true, &[&mode_smart, &mode_raw])?;

        let bar_while = CheckMenuItem::new(
            "Only while dictating",
            true,
            bar_visibility == BarVisibility::WhileDictating,
            None,
        );
        let bar_dock = CheckMenuItem::new(
            "Dock at screen edge",
            true,
            bar_visibility == BarVisibility::AlwaysDock,
            None,
        );
        let bar_sub = Submenu::with_items("Floating Bar", true, &[&bar_while, &bar_dock])?;

        let ram_hybrid = CheckMenuItem::new("Hybrid (Idle Unload)", true, ram == RamPolicy::Hybrid, None);
        let ram_ultra = CheckMenuItem::new(
            "Ultra-Low RAM (Zero Idle)",
            true,
            ram == RamPolicy::UltraLowRam,
            None,
        );
        let ram_warm = CheckMenuItem::new(
            "Always Warm (Instant)",
            true,
            ram == RamPolicy::AlwaysWarm,
            None,
        );
        let ram_sub = Submenu::with_items("Memory Policy", true, &[&ram_hybrid, &ram_ultra, &ram_warm])?;

        let pause_item = CheckMenuItem::new("Pause Hotkey", true, paused, None);
        let update_item = MenuItem::new("Check for Updates...", true, None);
        let quit_item = MenuItem::new("Quit Murmur", true, None);
        let quit_id = quit_item.id().clone();

        menu.append(&open_item)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&mode_sub)?;
        menu.append(&bar_sub)?;
        menu.append(&ram_sub)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&pause_item)?;
        menu.append(&update_item)?;
        menu.append(&quit_item)?;

        let icon = build_tray_icon(TrayVisualState::Idle);
        let tooltip = format!(
            "Murmur v{} — Local Voice Dictation",
            flow_core::current_version()
        );
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(&tooltip)
            .with_icon(icon)
            .build()?;

        Ok(Self {
            tray,
            open_id,
            mode_smart,
            mode_raw,
            bar_while,
            bar_dock,
            ram_hybrid,
            ram_ultra,
            ram_warm,
            pause_item,
            update_item,
            update_action: TrayUpdateClickAction::Check,
            quit_id,
        })
    }

    pub fn sync_update_state(
        &mut self,
        status: flow_core::UpdateStatus,
        version: Option<&str>,
        is_critical: bool,
    ) {
        let app_ver = flow_core::current_version();
        match (status, version) {
            (flow_core::UpdateStatus::Downloaded, Some(v)) => {
                self.update_action = TrayUpdateClickAction::Install;
                let label = if is_critical {
                    format!("Restart to Update (v{v} · Important)")
                } else {
                    format!("Restart to Update (v{v})")
                };
                self.update_item.set_text(label);
                let tip = if is_critical {
                    format!("Murmur v{app_ver} — Important update v{v} ready to install")
                } else {
                    format!("Murmur v{app_ver} — Update v{v} ready to install")
                };
                let _ = self.tray.set_tooltip(Some(&tip));
            }
            (flow_core::UpdateStatus::Available, Some(v)) if is_critical => {
                self.update_action = TrayUpdateClickAction::OpenDashboard;
                self.update_item
                    .set_text(format!("Important Update Available (v{v})"));
                let _ = self.tray.set_tooltip(Some(&format!(
                    "Murmur v{app_ver} — Important update v{v} available"
                )));
            }
            _ => {
                self.update_action = TrayUpdateClickAction::Check;
                self.update_item.set_text("Check for Updates...");
                let _ = self
                    .tray
                    .set_tooltip(Some(&format!("Murmur v{app_ver} — Local Voice Dictation")));
            }
        }
    }

    pub fn set_visual_state(&self, state: TrayVisualState) {
        let _ = self.tray.set_icon(Some(build_tray_icon(state)));
    }

    pub fn sync_checks(
        &self,
        mode: DictationMode,
        ram: RamPolicy,
        bar_visibility: BarVisibility,
        paused: bool,
    ) {
        self.mode_smart.set_checked(mode == DictationMode::Smart);
        self.mode_raw.set_checked(mode == DictationMode::Raw);
        self.bar_while
            .set_checked(bar_visibility == BarVisibility::WhileDictating);
        self.bar_dock
            .set_checked(bar_visibility == BarVisibility::AlwaysDock);
        self.ram_hybrid.set_checked(ram == RamPolicy::Hybrid);
        self.ram_ultra.set_checked(ram == RamPolicy::UltraLowRam);
        self.ram_warm.set_checked(ram == RamPolicy::AlwaysWarm);
        self.pause_item.set_checked(paused);
    }

    pub fn poll_actions(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if ev.id() != self.tray.id() {
                continue;
            }
            match ev {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    actions.push(TrayAction::OpenDashboard);
                }
                _ => {}
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.open_id {
                actions.push(TrayAction::OpenDashboard);
            } else if ev.id == self.quit_id {
                actions.push(TrayAction::Quit);
            } else if ev.id == *self.mode_smart.id() {
                actions.push(TrayAction::SetMode(DictationMode::Smart));
            } else if ev.id == *self.mode_raw.id() {
                actions.push(TrayAction::SetMode(DictationMode::Raw));
            } else if ev.id == *self.bar_while.id() {
                actions.push(TrayAction::SetBarVisibility(BarVisibility::WhileDictating));
            } else if ev.id == *self.bar_dock.id() {
                actions.push(TrayAction::SetBarVisibility(BarVisibility::AlwaysDock));
            } else if ev.id == *self.ram_hybrid.id() {
                actions.push(TrayAction::SetRamPolicy(RamPolicy::Hybrid));
            } else if ev.id == *self.ram_ultra.id() {
                actions.push(TrayAction::SetRamPolicy(RamPolicy::UltraLowRam));
            } else if ev.id == *self.ram_warm.id() {
                actions.push(TrayAction::SetRamPolicy(RamPolicy::AlwaysWarm));
            } else if ev.id == *self.pause_item.id() {
                actions.push(TrayAction::TogglePause);
            } else if ev.id == *self.update_item.id() {
                actions.push(match self.update_action {
                    TrayUpdateClickAction::Install => TrayAction::InstallUpdate,
                    TrayUpdateClickAction::OpenDashboard => TrayAction::OpenDashboard,
                    TrayUpdateClickAction::Check => TrayAction::CheckForUpdates,
                });
            }
        }
        actions
    }
}

fn drain_tray_channels() {
    while TrayIconEvent::receiver().try_recv().is_ok() {}
    while MenuEvent::receiver().try_recv().is_ok() {}
}

fn build_tray_icon(state: TrayVisualState) -> Icon {
    let size = 32u32;
    let mut pixmap = Pixmap::new(size, size).unwrap();

    let (bg, fg) = match state {
        TrayVisualState::Idle => (
            Color::from_rgba8(20, 20, 24, 255),
            Color::from_rgba8(244, 244, 245, 255),
        ),
        TrayVisualState::Listening => (
            Color::from_rgba8(17, 24, 39, 255),
            Color::from_rgba8(52, 211, 153, 255),
        ),
        TrayVisualState::Refining => (
            Color::from_rgba8(30, 27, 75, 255),
            Color::from_rgba8(167, 139, 250, 255),
        ),
        TrayVisualState::Paused => (
            Color::from_rgba8(39, 39, 42, 255),
            Color::from_rgba8(113, 113, 122, 255),
        ),
    };

    let mut pb = PathBuilder::new();
    let r = 9.0;
    pb.move_to(r, 2.0);
    pb.line_to(30.0 - r, 2.0);
    pb.quad_to(30.0, 2.0, 30.0, 2.0 + r);
    pb.line_to(30.0, 30.0 - r);
    pb.quad_to(30.0, 30.0, 30.0 - r, 30.0);
    pb.line_to(r, 30.0);
    pb.quad_to(2.0, 30.0, 2.0, 30.0 - r);
    pb.line_to(2.0, 2.0 + r);
    pb.quad_to(2.0, 2.0, r, 2.0);
    pb.close();

    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(bg);
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    let mut bar_paint = Paint::default();
    bar_paint.set_color(fg);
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

    Icon::from_rgba(pixmap.take(), size, size).expect("valid 32x32 icon")
}
