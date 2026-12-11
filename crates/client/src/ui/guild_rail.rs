//! Far-left guild rail: DM toggle, guild icons, and the create/join modal.

use discord_shared::models::Guild;
use eframe::egui;

use crate::app::{App, GuildModalTab};
use crate::ui::theme;

/// Draw the guild rail and, when open, the create/join modal.
pub fn draw(app: &mut App, ui: &mut egui::Ui) {
    ui.add_space(10.0);
    ui.vertical_centered(|ui| {
        if dm_button(ui, app.dm_mode()).clicked() {
            app.toggle_dm();
        }
    });

    ui.add_space(4.0);
    ui.separator();

    let guilds = app.guilds.clone();
    let mut selected = None;

    let button_height = 58.0_f32;
    let content_height = (ui.available_height() - button_height).max(0.0);

    egui::ScrollArea::vertical()
        .max_height(content_height)
        .show(ui, |ui| {
            ui.add_space(10.0);
            for guild in &guilds {
                let active = app.selected_guild == Some(guild.id);
                if guild_button(ui, guild, active) {
                    selected = Some(guild.id);
                }
                ui.add_space(2.0);
            }
            if guilds.is_empty() {
                ui.label(
                    egui::RichText::new("No servers yet")
                        .size(11.0)
                        .color(theme::TEXT_FAINT),
                );
            }
        });

    if let Some(guild_id) = selected {
        app.open_guild(guild_id, None);
    }

    ui.add_space(4.0);
    ui.vertical_centered(|ui| {
        if add_button(ui).clicked() {
            app.open_guild_modal();
        }
    });
}

/// The round DM toggle at the top of the rail.
fn dm_button(ui: &mut egui::Ui, active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::click());
    let painter = ui.painter();

    let fill = if active {
        theme::ACCENT.gamma_multiply(0.45)
    } else {
        theme::BG_ELEVATED.gamma_multiply(0.9)
    };
    let stroke = if active {
        egui::Stroke::new(1.5_f32, theme::ACCENT)
    } else {
        egui::Stroke::new(1.0_f32, theme::BORDER)
    };

    painter.rect(rect, 12.0, fill, stroke);

    let bubble = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 11.0, rect.top() + 12.0),
        egui::vec2(44.0 - 22.0, 44.0 - 26.0),
    );
    let color = if active {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };
    painter.rect(bubble, 7.0, color, egui::Stroke::NONE);
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(bubble.center().x - 6.0, bubble.bottom()),
            egui::pos2(bubble.center().x + 6.0, bubble.bottom()),
            egui::pos2(bubble.center().x, bubble.bottom() + 6.0),
        ],
        color,
        egui::Stroke::NONE,
    ));

    response.clone().on_hover_text("Direct messages");
    response
}

/// A round guild icon with an active-state pill on its left edge.
fn guild_button(ui: &mut egui::Ui, guild: &Guild, active: bool) -> bool {
    const SIZE: f32 = 48.0;

    let (rect, response) = ui.allocate_exact_size(egui::vec2(SIZE, SIZE), egui::Sense::click());
    let painter = ui.painter();

    if active {
        let pill = egui::Rect::from_min_max(
            egui::pos2(rect.left() - 9.0, rect.center().y - 9.0),
            egui::pos2(rect.left() - 5.0, rect.center().y + 9.0),
        );
        painter.rect(pill, 2.0, theme::ACCENT, egui::Stroke::NONE);
    }

    let fill = if active {
        theme::BG_ELEVATED
    } else {
        theme::BG_ELEVATED.gamma_multiply(0.9)
    };

    painter.circle(
        rect.center(),
        SIZE / 2.0 - 3.0,
        fill,
        egui::Stroke::new(1.0_f32, theme::BORDER),
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        theme::initials(&guild.name),
        egui::FontId::proportional(15.0),
        theme::TEXT,
    );

    response
        .clone()
        .on_hover_text(format!("{} — {} members", guild.name, guild.member_count));
    response.clicked()
}

/// The round "+" button at the bottom of the rail.
fn add_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::click());
    let painter = ui.painter();

    painter.rect(
        rect,
        12.0,
        theme::BG_ELEVATED,
        egui::Stroke::new(1.0_f32, theme::BORDER),
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "+",
        egui::FontId::proportional(22.0),
        theme::TEXT_MUTED,
    );

    response.clone().on_hover_text("Create or join a server");
    response
}

/// Draw the create/join modal when it is open.
pub fn draw_guild_modal(app: &mut App, ctx: &egui::Context) {
    let Some(modal) = app.guild_modal.clone() else {
        return;
    };

    let mut draft = modal;
    let mut open = true;
    let mut close = false;
    let mut submit_create: Option<String> = None;
    let mut submit_join: Option<String> = None;

    egui::Window::new("Create or join a server")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_min_width(380.0);
            ui.add_space(6.0);

            let create_tab = ui
                .selectable_label(draft.tab == GuildModalTab::Create, "Create server")
                .clicked();
            let join_tab = ui
                .selectable_label(draft.tab == GuildModalTab::Join, "Join server")
                .clicked();

            if create_tab {
                draft.tab = GuildModalTab::Create;
                draft.error = None;
            }
            if join_tab {
                draft.tab = GuildModalTab::Join;
                draft.error = None;
            }

            ui.add_space(10.0);

            match draft.tab {
                GuildModalTab::Create => {
                    ui.label(
                        egui::RichText::new("Server name")
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.name)
                            .hint_text("e.g. Rustaceans")
                            .font(egui::TextStyle::Body)
                            .desired_width(f32::INFINITY),
                    );
                }
                GuildModalTab::Join => {
                    ui.label(
                        egui::RichText::new("Server id or link")
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut draft.guild_id)
                            .hint_text("Paste a UUID or a server link")
                            .font(egui::TextStyle::Body)
                            .desired_width(f32::INFINITY),
                    );
                }
            }

            ui.add_space(8.0);

            if let Some(error) = &draft.error {
                ui.label(egui::RichText::new(error).size(12.0).color(theme::DANGER));
            }

            ui.add_space(10.0);

            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    close = true;
                }

                let label = if draft.tab == GuildModalTab::Create {
                    "Create"
                } else {
                    "Join"
                };

                if ui
                    .add_sized(
                        [110.0, 32.0],
                        egui::Button::new(egui::RichText::new(label).strong()),
                    )
                    .clicked()
                {
                    match draft.tab {
                        GuildModalTab::Create => {
                            submit_create = Some(draft.name.trim().to_string())
                        }
                        GuildModalTab::Join => {
                            submit_join = Some(draft.guild_id.trim().to_string())
                        }
                    }
                }
            });
        });

    if close || !open {
        app.guild_modal = None;
        return;
    }

    if let Some(name) = submit_create {
        if let Some(modal) = app.guild_modal.as_mut() {
            modal.tab = GuildModalTab::Create;
            modal.name = name.clone();
            modal.error = None;
        }
        app.submit_guild_modal();
    } else if let Some(raw) = submit_join {
        if let Some(modal) = app.guild_modal.as_mut() {
            modal.tab = GuildModalTab::Join;
            modal.guild_id = raw.clone();
            modal.error = None;
        }
        app.submit_guild_modal();
    }
}
