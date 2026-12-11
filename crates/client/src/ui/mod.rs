//! UI composition: the auth screen, the four-column layout and modals.

pub mod auth;
pub mod chat;
pub mod guild_rail;
pub mod members;
pub mod sidebar;
pub mod theme;

use eframe::egui;

use crate::app::{App, Screen};

/// Draw one frame: either the auth screen or the full client.
pub fn draw(app: &mut App, ctx: &egui::Context) {
    theme::apply(ctx);

    if app.screen() == Screen::Auth {
        auth::draw(app, ctx);
        return;
    }

    draw_banner(app, ctx);

    egui::TopBottomPanel::top("status_bar")
        .exact_height(24.0)
        .show(ctx, |ui| status_bar(app, ui));

    egui::SidePanel::left("guild_rail")
        .exact_width(72.0)
        .show(ctx, |ui| guild_rail::draw(app, ui));

    egui::SidePanel::left("channel_sidebar")
        .exact_width(240.0)
        .show(ctx, |ui| sidebar::draw(app, ui));

    if ctx.screen_rect().width() >= 1100.0 {
        egui::SidePanel::right("member_list")
            .exact_width(240.0)
            .show(ctx, |ui| members::draw(app, ui));
    }

    egui::CentralPanel::default().show(ctx, |ui| chat::draw(app, ui));

    guild_rail::draw_guild_modal(app, ctx);
    sidebar::draw_channel_modal(app, ctx);
    sidebar::draw_dm_modal(app, ctx);
}

fn draw_banner(app: &mut App, ctx: &egui::Context) {
    let Some(text) = app.banner_text().map(str::to_string) else {
        return;
    };

    egui::TopBottomPanel::top("error_banner")
        .exact_height(34.0)
        .show(ctx, |ui| {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.colored_label(theme::DANGER, "!");

                ui.label(egui::RichText::new(text).size(12.5).color(theme::TEXT));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("✕").clicked() {
                        app.dismiss_banner();
                    }
                });
            });
        });
}

fn status_bar(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);

        let (color, text) = if app.connected() {
            (theme::SUCCESS, "Connected")
        } else {
            (
                theme::WARNING,
                if app.status().is_empty() {
                    "Connecting…"
                } else {
                    app.status()
                },
            )
        };

        ui.colored_label(color, "●");
        ui.label(
            egui::RichText::new(text)
                .size(12.0)
                .color(theme::TEXT_MUTED),
        );

        if let Some(guild_id) = app.selected_guild() {
            if let Some(guild) = app.guild(guild_id) {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(&guild.name)
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                );
                if let Some(channel) = app.selected_channel() {
                    ui.label(
                        egui::RichText::new(format!("/ #{}", channel.name))
                            .size(12.0)
                            .color(theme::TEXT_FAINT),
                    );
                }
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(app.server_url())
                    .size(11.0)
                    .color(theme::TEXT_FAINT),
            );
        });
    });
}
