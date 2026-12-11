//! Discord-inspired dark theme: colors, avatars and formatting helpers.

use chrono::{DateTime, Local, Utc};
use discord_shared::models::UserStatus;
use eframe::egui;

pub const BG_RAIL: egui::Color32 = egui::Color32::from_rgb(30, 31, 34);
pub const BG_SIDEBAR: egui::Color32 = egui::Color32::from_rgb(43, 45, 49);
pub const BG_CHAT: egui::Color32 = egui::Color32::from_rgb(49, 51, 56);
pub const BG_ELEVATED: egui::Color32 = egui::Color32::from_rgb(56, 58, 64);
pub const BG_HOVER: egui::Color32 = egui::Color32::from_rgb(64, 66, 72);
pub const BG_INPUT: egui::Color32 = egui::Color32::from_rgb(30, 31, 34);

pub const TEXT: egui::Color32 = egui::Color32::from_rgb(221, 224, 226);
pub const TEXT_MUTED: egui::Color32 = egui::Color32::from_rgb(148, 155, 164);
pub const TEXT_FAINT: egui::Color32 = egui::Color32::from_rgb(115, 121, 131);

pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(88, 101, 242);
pub const SUCCESS: egui::Color32 = egui::Color32::from_rgb(35, 165, 90);
pub const DANGER: egui::Color32 = egui::Color32::from_rgb(242, 63, 67);
pub const WARNING: egui::Color32 = egui::Color32::from_rgb(240, 178, 50);
pub const BORDER: egui::Color32 = egui::Color32::from_rgb(64, 67, 74);

const AVATAR_COLORS: [egui::Color32; 8] = [
    egui::Color32::from_rgb(88, 101, 242),
    egui::Color32::from_rgb(35, 165, 90),
    egui::Color32::from_rgb(237, 66, 69),
    egui::Color32::from_rgb(240, 178, 50),
    egui::Color32::from_rgb(155, 89, 182),
    egui::Color32::from_rgb(52, 152, 219),
    egui::Color32::from_rgb(230, 126, 34),
    egui::Color32::from_rgb(233, 30, 99),
];

/// Install the application-wide dark visuals and typography.
pub fn apply(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CHAT;
    visuals.window_fill = BG_ELEVATED;
    visuals.extreme_bg_color = BG_RAIL;
    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 6.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
    ctx.set_style(style);
}

/// Draw a circular avatar with initials and an optional status dot.
pub fn avatar(
    ui: &mut egui::Ui,
    label: &str,
    status: Option<UserStatus>,
    size: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let color = avatar_color(label);
    let painter = ui.painter();

    painter.circle(rect.center(), size / 2.0, color, egui::Stroke::NONE);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initials(label),
        egui::FontId::proportional(size * 0.38),
        contrast_color(color),
    );

    if let Some(status) = status {
        let diameter = (size * 0.22).max(6.0);
        let center = egui::pos2(rect.right() - size * 0.17, rect.bottom() - size * 0.17);
        painter.circle(
            center,
            diameter / 2.0 + 1.5,
            egui::Color32::from_rgb(24, 25, 28),
            egui::Stroke::NONE,
        );
        painter.circle(
            center,
            diameter / 2.0,
            status_color(status),
            egui::Stroke::NONE,
        );
    }

    response
}

/// Pick one of a fixed palette from a name so avatars are stable per user.
pub fn avatar_color(name: &str) -> egui::Color32 {
    let hash = name.bytes().fold(0usize, |acc, byte| {
        acc.wrapping_mul(31).wrapping_add(byte as usize)
    });
    AVATAR_COLORS[hash % AVATAR_COLORS.len()]
}

fn contrast_color(color: egui::Color32) -> egui::Color32 {
    let luma = 0.2126 * color.r() as f32 + 0.7152 * color.g() as f32 + 0.0722 * color.b() as f32;
    if luma > 140.0 {
        egui::Color32::from_rgb(20, 21, 24)
    } else {
        egui::Color32::from_rgb(240, 241, 245)
    }
}

/// Up to two initials for a display name or username.
pub fn initials(name: &str) -> String {
    let mut parts = name.split_whitespace();

    match (parts.next(), parts.next()) {
        (Some(first), Some(second)) => {
            let mut initials = String::new();
            initials.extend(first.chars().take(1));
            initials.extend(second.chars().take(1));
            initials.to_uppercase()
        }
        (Some(first), None) => first.chars().take(2).collect::<String>().to_uppercase(),
        (None, Some(second)) => second.chars().take(2).collect::<String>().to_uppercase(),
        (None, None) => "?".to_string(),
    }
}

pub fn status_color(status: UserStatus) -> egui::Color32 {
    match status {
        UserStatus::Online => SUCCESS,
        UserStatus::Idle => WARNING,
        UserStatus::Dnd => DANGER,
        UserStatus::Invisible | UserStatus::Offline => TEXT_FAINT,
    }
}

/// Whether the status means the user can receive messages.
pub fn is_online(status: UserStatus) -> bool {
    matches!(
        status,
        UserStatus::Online | UserStatus::Idle | UserStatus::Dnd
    )
}

/// Clock time for today, date and time otherwise.
pub fn timestamp(created: DateTime<Utc>) -> String {
    let local = created.with_timezone(&Local);
    if local.date_naive() == Local::now().date_naive() {
        local.format("%H:%M").to_string()
    } else {
        local.format("%b %d, %Y %H:%M").to_string()
    }
}

/// "Today", "Yesterday" or a full date, for message date separators.
pub fn day_label(created: DateTime<Utc>) -> String {
    let local = created.with_timezone(&Local);
    let now = Local::now();
    let days = (now - local).num_days();

    if days == 0 {
        "Today".to_string()
    } else if days == 1 {
        "Yesterday".to_string()
    } else {
        local.format("%b %d, %Y").to_string()
    }
}

/// Truncate text to a maximum number of characters, adding an ellipsis.
pub fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }

    let mut shortened: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    shortened.push('…');
    shortened
}
