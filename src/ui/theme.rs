use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Rect, Stroke, Vec2};

const APP_ICON_ICO: &[u8] = include_bytes!("../../assets/icon.ico");

#[derive(Clone, Copy)]
pub struct Palette {
    pub editor_bg: Color32,
    pub chrome_bg: Color32,
    pub tab_inactive_bg: Color32,
    pub tab_inactive_hover: Color32,
    pub card_bg: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub danger: Color32,
    pub danger_hover: Color32,
    pub lock_closed: Color32,
    pub lock_open: Color32,
}

impl Palette {
    pub fn for_visuals(visuals: &egui::Visuals) -> Self {
        if visuals.dark_mode {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn light() -> Self {
        Self {
            editor_bg: Color32::from_rgb(255, 255, 255),
            chrome_bg: Color32::from_rgb(243, 244, 246),
            tab_inactive_bg: Color32::from_rgb(233, 236, 239),
            tab_inactive_hover: Color32::from_rgb(222, 226, 230),
            card_bg: Color32::from_rgb(248, 250, 252),
            border: Color32::from_rgb(203, 213, 225),
            border_subtle: Color32::from_rgb(226, 232, 240),
            text_primary: Color32::from_rgb(24, 24, 27),
            text_muted: Color32::from_rgb(100, 116, 139),
            accent: Color32::from_rgb(37, 99, 235),
            accent_hover: Color32::from_rgb(29, 78, 216),
            danger: Color32::from_rgb(220, 38, 38),
            danger_hover: Color32::from_rgb(185, 28, 28),
            lock_closed: Color32::from_rgb(217, 119, 6),
            lock_open: Color32::from_rgb(22, 163, 74),
        }
    }

    pub fn dark() -> Self {
        Self {
            editor_bg: Color32::from_rgb(30, 30, 34),
            chrome_bg: Color32::from_rgb(22, 22, 26),
            tab_inactive_bg: Color32::from_rgb(37, 37, 43),
            tab_inactive_hover: Color32::from_rgb(46, 46, 54),
            card_bg: Color32::from_rgb(37, 37, 43),
            border: Color32::from_rgb(63, 63, 74),
            border_subtle: Color32::from_rgb(48, 48, 56),
            text_primary: Color32::from_rgb(241, 245, 249),
            text_muted: Color32::from_rgb(148, 163, 184),
            accent: Color32::from_rgb(59, 130, 246),
            accent_hover: Color32::from_rgb(37, 99, 235),
            danger: Color32::from_rgb(220, 38, 38),
            danger_hover: Color32::from_rgb(185, 28, 28),
            lock_closed: Color32::from_rgb(245, 158, 11),
            lock_open: Color32::from_rgb(34, 197, 94),
        }
    }
}

fn build_style(base: &egui::Style, dark_mode: bool) -> egui::Style {
    let palette = if dark_mode {
        Palette::dark()
    } else {
        Palette::light()
    };

    let mut visuals = if dark_mode {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.panel_fill = palette.chrome_bg;
    visuals.window_fill = palette.editor_bg;
    visuals.extreme_bg_color = if dark_mode {
        Color32::from_rgb(24, 24, 28)
    } else {
        Color32::from_rgb(255, 255, 255)
    };
    visuals.faint_bg_color = palette.card_bg;
    visuals.override_text_color = Some(palette.text_primary);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.menu_corner_radius = CornerRadius::same(6);

    visuals.selection.bg_fill = if dark_mode {
        Color32::from_rgba_unmultiplied(59, 130, 246, 90)
    } else {
        Color32::from_rgba_unmultiplied(37, 99, 235, 50)
    };
    visuals.selection.stroke = Stroke::new(1.5, palette.accent);

    visuals.widgets.noninteractive.bg_fill = palette.chrome_bg;
    visuals.widgets.noninteractive.weak_bg_fill = palette.chrome_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(5);

    visuals.widgets.inactive.bg_fill = if dark_mode {
        Color32::from_rgb(44, 44, 52)
    } else {
        Color32::from_rgb(241, 245, 249)
    };
    visuals.widgets.inactive.weak_bg_fill = visuals.widgets.inactive.bg_fill;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

    visuals.widgets.hovered.bg_fill = if dark_mode {
        Color32::from_rgb(56, 56, 66)
    } else {
        Color32::from_rgb(226, 232, 240)
    };
    visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);

    visuals.widgets.active.bg_fill = if dark_mode {
        Color32::from_rgb(66, 66, 78)
    } else {
        Color32::from_rgb(203, 213, 225)
    };
    visuals.widgets.active.weak_bg_fill = visuals.widgets.active.bg_fill;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.active.corner_radius = CornerRadius::same(5);

    visuals.widgets.open.bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.open.weak_bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.open.corner_radius = CornerRadius::same(5);

    let mut style = base.clone();
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.window_margin = Margin::same(14);
    style
}

pub fn apply_theme(ctx: &egui::Context, dark_mode: bool) {
    let base = (*ctx.global_style()).clone();
    ctx.set_style_of(egui::Theme::Light, build_style(&base, false));
    ctx.set_style_of(egui::Theme::Dark, build_style(&base, true));
    let (theme, system_theme) = if dark_mode {
        (egui::Theme::Dark, egui::SystemTheme::Dark)
    } else {
        (egui::Theme::Light, egui::SystemTheme::Light)
    };
    ctx.set_theme(theme);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(system_theme));
    apply_native_titlebar_theme(dark_mode);
}

pub fn apply_native_titlebar_theme(dark_mode: bool) {
    #[cfg(windows)]
    {
        windows_titlebar::apply(dark_mode);
    }
    #[cfg(not(windows))]
    {
        let _ = dark_mode;
    }
}

#[cfg(windows)]
#[allow(clippy::upper_case_acronyms)]
mod windows_titlebar {
    use std::ffi::c_void;
    use std::mem::size_of;

    use super::Palette;

    type HWND = *mut c_void;
    type BOOL = i32;
    type DWORD = u32;
    type LPARAM = isize;
    type HRESULT = i32;

    const DWMWA_USE_IMMERSIVE_DARK_MODE: DWORD = 20;
    const DWMWA_CAPTION_COLOR: DWORD = 35;
    const DWMWA_TEXT_COLOR: DWORD = 36;

    #[link(name = "user32")]
    extern "system" {
        fn EnumThreadWindows(
            dw_thread_id: DWORD,
            lpfn: unsafe extern "system" fn(HWND, LPARAM) -> BOOL,
            lparam: LPARAM,
        ) -> BOOL;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> DWORD;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: HWND,
            dw_attribute: DWORD,
            pv_attribute: *const c_void,
            cb_attribute: DWORD,
        ) -> HRESULT;
    }

    fn colorref(c: eframe::egui::Color32) -> DWORD {
        (c.r() as DWORD) | ((c.g() as DWORD) << 8) | ((c.b() as DWORD) << 16)
    }

    unsafe extern "system" fn apply_to_hwnd(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let dark_mode = lparam != 0;
        let palette = if dark_mode {
            Palette::dark()
        } else {
            Palette::light()
        };
        let dark: BOOL = if dark_mode { 1 } else { 0 };
        let caption = colorref(palette.chrome_bg);
        let text = colorref(palette.text_primary);

        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL).cast(),
            size_of::<BOOL>() as DWORD,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&caption as *const DWORD).cast(),
            size_of::<DWORD>() as DWORD,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            (&text as *const DWORD).cast(),
            size_of::<DWORD>() as DWORD,
        );
        1
    }

    pub fn apply(dark_mode: bool) {
        unsafe {
            let thread_id = GetCurrentThreadId();
            let _ = EnumThreadWindows(thread_id, apply_to_hwnd, isize::from(dark_mode));
        }
    }
}

pub fn primary_button(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    min_size: Vec2,
) -> egui::Response {
    let palette = Palette::for_visuals(ui.visuals());
    ui.scope(|ui| {
        let visuals = ui.visuals_mut();
        visuals.widgets.inactive.weak_bg_fill = palette.accent;
        visuals.widgets.inactive.bg_fill = palette.accent;
        visuals.widgets.inactive.bg_stroke = Stroke::NONE;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, Color32::WHITE);

        visuals.widgets.hovered.weak_bg_fill = palette.accent_hover;
        visuals.widgets.hovered.bg_fill = palette.accent_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::NONE;
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);

        visuals.widgets.active.weak_bg_fill = palette.accent_hover;
        visuals.widgets.active.bg_fill = palette.accent_hover;
        visuals.widgets.active.bg_stroke = Stroke::NONE;
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);

        ui.add_enabled_ui(enabled, |ui| {
            ui.add_sized(min_size, egui::Button::new(label))
        })
        .inner
    })
    .inner
}

pub fn danger_button(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    min_size: Vec2,
) -> egui::Response {
    let palette = Palette::for_visuals(ui.visuals());
    ui.scope(|ui| {
        let visuals = ui.visuals_mut();
        visuals.widgets.inactive.weak_bg_fill = palette.danger;
        visuals.widgets.inactive.bg_fill = palette.danger;
        visuals.widgets.inactive.bg_stroke = Stroke::NONE;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, Color32::WHITE);

        visuals.widgets.hovered.weak_bg_fill = palette.danger_hover;
        visuals.widgets.hovered.bg_fill = palette.danger_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::NONE;
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);

        visuals.widgets.active.weak_bg_fill = palette.danger_hover;
        visuals.widgets.active.bg_fill = palette.danger_hover;
        visuals.widgets.active.bg_stroke = Stroke::NONE;
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);

        ui.add_enabled_ui(enabled, |ui| {
            ui.add_sized(min_size, egui::Button::new(label))
        })
        .inner
    })
    .inner
}

/// Paints a crisp vector padlock icon without relying on system emoji fonts.
pub fn draw_lock_icon(ui: &mut egui::Ui, locked: bool, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let painter = ui.painter();

    let body_top = rect.top() + size * 0.44;
    let body_rect = Rect::from_min_max(
        Pos2::new(rect.left() + size * 0.16, body_top),
        Pos2::new(rect.right() - size * 0.16, rect.bottom() - size * 0.08),
    );
    painter.rect_filled(body_rect, CornerRadius::same((size * 0.14).round() as u8), color);

    let stroke = Stroke::new((size * 0.12).max(1.3), color);
    let cx = rect.center().x;
    let shackle_r = size * 0.21;
    let arc_cy = body_top - size * 0.10;
    let segments = 10;

    if locked {
        let mut pts = Vec::with_capacity(segments + 3);
        pts.push(Pos2::new(cx - shackle_r, body_top + 1.0));
        for i in 0..=segments {
            let t = std::f32::consts::PI * (1.0 - (i as f32) / (segments as f32));
            pts.push(Pos2::new(cx + shackle_r * t.cos(), arc_cy - shackle_r * t.sin()));
        }
        pts.push(Pos2::new(cx + shackle_r, body_top + 1.0));
        painter.add(egui::Shape::line(pts, stroke));
    } else {
        // Unlocked: shackle lifted and open on the right side.
        let open_cy = arc_cy - size * 0.08;
        let mut pts = Vec::with_capacity(segments + 2);
        pts.push(Pos2::new(cx - shackle_r, body_top + 1.0));
        for i in 0..=segments {
            let t = std::f32::consts::PI * (1.0 - (i as f32) / (segments as f32));
            pts.push(Pos2::new(cx + shackle_r * t.cos(), open_cy - shackle_r * t.sin()));
        }
        painter.add(egui::Shape::line(pts, stroke));
    }
}

/// Decodes the embedded 32-bit BGRA ICO (`assets/icon.ico`) into `egui::IconData`.
pub fn load_app_icon() -> Option<egui::IconData> {
    if APP_ICON_ICO.len() < 22 {
        return None;
    }
    let width = match APP_ICON_ICO[6] {
        0 => 256u32,
        w => w as u32,
    };
    let height = match APP_ICON_ICO[7] {
        0 => 256u32,
        h => h as u32,
    };
    let bpp = u16::from_le_bytes([APP_ICON_ICO[12], APP_ICON_ICO[13]]);
    let offset = u32::from_le_bytes([
        APP_ICON_ICO[18],
        APP_ICON_ICO[19],
        APP_ICON_ICO[20],
        APP_ICON_ICO[21],
    ]) as usize;

    if bpp != 32 || offset + 40 > APP_ICON_ICO.len() {
        return None;
    }
    let header_size = u32::from_le_bytes([
        APP_ICON_ICO[offset],
        APP_ICON_ICO[offset + 1],
        APP_ICON_ICO[offset + 2],
        APP_ICON_ICO[offset + 3],
    ]) as usize;
    let pixels_start = offset + header_size;
    let pixel_bytes = (width * height * 4) as usize;
    if pixels_start + pixel_bytes > APP_ICON_ICO.len() {
        return None;
    }

    let src = &APP_ICON_ICO[pixels_start..pixels_start + pixel_bytes];
    let mut rgba = vec![0u8; pixel_bytes];
    let row_bytes = (width * 4) as usize;
    // ICO DIB rows are stored bottom-to-top in BGRA order.
    for y in 0..height as usize {
        let src_row = (height as usize - 1 - y) * row_bytes;
        let dst_row = y * row_bytes;
        for x in 0..width as usize {
            let s = src_row + x * 4;
            let d = dst_row + x * 4;
            rgba[d] = src[s + 2];
            rgba[d + 1] = src[s + 1];
            rgba[d + 2] = src[s];
            rgba[d + 3] = src[s + 3];
        }
    }

    Some(egui::IconData {
        rgba,
        width,
        height,
    })
}
