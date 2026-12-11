//! Right-hand member list, grouped by online/offline status.

use discord_shared::models::GuildMember;
use eframe::egui;
use uuid::Uuid;

use crate::app::App;
use crate::ui::theme;

/// Draw the member roster column.
pub fn draw(app: &mut App, ui: &mut egui::Ui) {
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("MEMBERS")
                .size(11.0)
                .strong()
                .color(theme::TEXT_MUTED),
        );
        ui.label(
            egui::RichText::new(format!("({})", app.members.len()))
                .size(11.0)
                .color(theme::TEXT_FAINT),
        );
    });
    ui.add_space(6.0);
    ui.separator();

    let self_id = app.user().map(|user| user.id);
    let is_typing = |user_id: Uuid| app.is_typing(user_id);
    let online: Vec<&GuildMember> = app
        .members
        .iter()
        .filter(|member| theme::is_online(member.status))
        .collect();
    let offline: Vec<&GuildMember> = app
        .members
        .iter()
        .filter(|member| !theme::is_online(member.status))
        .collect();

    egui::ScrollArea::vertical().show(ui, |ui| {
        group(ui, "Online", &online, self_id, is_typing);
        ui.add_space(10.0);
        group(ui, "Offline", &offline, self_id, is_typing);

        if app.members.is_empty() {
            ui.label(
                egui::RichText::new("No members yet.")
                    .size(12.0)
                    .color(theme::TEXT_FAINT),
            );
        }
    });
}

fn group(
    ui: &mut egui::Ui,
    title: &str,
    members: &[&GuildMember],
    self_id: Option<Uuid>,
    is_typing: impl Fn(Uuid) -> bool,
) {
    ui.label(
        egui::RichText::new(title.to_uppercase())
            .size(11.0)
            .strong()
            .color(theme::TEXT_FAINT),
    );
    ui.add_space(2.0);

    for member in members {
        let height = 26.0_f32;
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::hover(),
        );
        let painter = ui.painter();

        if response.hovered() {
            painter.rect(rect, 4.0, theme::BG_HOVER, egui::Stroke::NONE);
        }

        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        row.add_space(8.0);
        theme::avatar(&mut row, member.label(), Some(member.status), 20.0);
        row.add_space(6.0);

        let color = if theme::is_online(member.status) {
            theme::TEXT
        } else {
            theme::TEXT_MUTED
        };
        row.label(
            egui::RichText::new(theme::truncate(member.label(), 24))
                .size(13.0)
                .color(color),
        );
        if Some(member.user_id) == self_id {
            row.label(
                egui::RichText::new("(you)")
                    .size(10.0)
                    .color(theme::TEXT_FAINT),
            );
        }
        if is_typing(member.user_id) {
            row.label(
                egui::RichText::new("typing")
                    .size(10.0)
                    .color(theme::WARNING),
            );
        }

        response.on_hover_text(format!(
            "{} (@{}) — joined {}",
            member.label(),
            member.handle(),
            member.joined_at.format("%b %d, %Y")
        ));
    }
}
