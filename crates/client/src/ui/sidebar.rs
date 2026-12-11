//! Channel sidebar: guild header, text channels, and the user profile bar.

use discord_shared::models::{Channel, ChannelType, DmConversation, GuildMember, User, UserStatus};
use eframe::egui;

use crate::app::App;
use crate::ui::chat::display_name;
use crate::ui::theme;

/// Draw the channel sidebar (or the direct-message member browser).
pub fn draw(app: &mut App, ui: &mut egui::Ui) {
    if app.dm_mode() {
        draw_dm_sidebar(app, ui);
        return;
    }

    let Some(guild_id) = app.selected_guild else {
        ui.add_space(16.0);
        ui.label(
            egui::RichText::new("No server selected")
                .size(13.0)
                .color(theme::TEXT_MUTED),
        );
        return;
    };

    let guild_name = app
        .guild(guild_id)
        .map(|guild| guild.name.clone())
        .unwrap_or_else(|| "Server".to_string());

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(&guild_name)
                    .size(15.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.label(
                egui::RichText::new(format!("{} members", app.members.len()))
                    .size(11.0)
                    .color(theme::TEXT_MUTED),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("+").clicked() {
                app.open_channel_modal();
            }
        });
    });
    ui.add_space(4.0);
    ui.separator();

    let profile_height = 54.0_f32;
    let list_height = (ui.available_height() - profile_height - 8.0).max(0.0);

    egui::ScrollArea::vertical()
        .max_height(list_height)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new("TEXT CHANNELS")
                    .size(11.0)
                    .strong()
                    .color(theme::TEXT_FAINT),
            );
            ui.add_space(4.0);

            let channels: Vec<Channel> = app
                .channels
                .iter()
                .filter(|channel| {
                    matches!(channel.kind, ChannelType::Text | ChannelType::Announcement)
                })
                .cloned()
                .collect();

            let selected = app.selected_channel;
            let current_guild = app.selected_guild;

            for channel in &channels {
                let active = selected == Some(channel.id) && current_guild == channel.guild_id;
                let response = channel_row(ui, channel, active);
                if response.clicked() {
                    app.select_channel(channel.id);
                }
            }

            if channels.is_empty() {
                ui.label(
                    egui::RichText::new("No channels yet")
                        .size(12.0)
                        .color(theme::TEXT_FAINT),
                );
            }
        });

    ui.add_space(4.0);
    profile_bar(app, ui);
}

fn channel_row(ui: &mut egui::Ui, channel: &Channel, active: bool) -> egui::Response {
    let height = 28.0_f32;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let painter = ui.painter();

    if active {
        painter.rect(
            rect,
            4.0,
            theme::ACCENT.gamma_multiply(0.30),
            egui::Stroke::NONE,
        );
    }

    let color = if active {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };

    painter.text(
        rect.left_center() + egui::vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "#",
        egui::FontId::proportional(14.0),
        if active {
            theme::TEXT_MUTED
        } else {
            theme::TEXT_FAINT
        },
    );
    painter.text(
        rect.left_center() + egui::vec2(24.0, 0.0),
        egui::Align2::LEFT_CENTER,
        &channel.name,
        egui::FontId::proportional(14.0),
        color,
    );

    response.clone().on_hover_text(
        channel
            .topic
            .clone()
            .unwrap_or_else(|| format!("#{}", channel.name)),
    );
    response
}

fn profile_bar(app: &mut App, ui: &mut egui::Ui) {
    egui::Frame::none()
        .fill(theme::BG_RAIL.gamma_multiply(0.75))
        .inner_margin(egui::Margin::same(8.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let Some(user) = app.user().cloned() else {
                    ui.label(
                        egui::RichText::new("Not signed in")
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                    );
                    return;
                };

                let status = app
                    .selected_guild()
                    .and_then(|_| app.member(user.id))
                    .map(|member| member.status)
                    .unwrap_or(UserStatus::Online);

                let name = if user.display_name.trim().is_empty() {
                    user.username.as_str()
                } else {
                    user.display_name.as_str()
                };

                theme::avatar(ui, name, Some(status), 30.0);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(name)
                            .size(13.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.label(
                        egui::RichText::new(format!("@{}", user.username))
                            .size(11.0)
                            .color(theme::TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Logout").clicked() {
                        app.sign_out();
                    }
                });
            });
        });
}

/// The sidebar in direct-message mode: the conversation list, a "start new
/// DM" button and the member roster below.
fn draw_dm_sidebar(app: &mut App, ui: &mut egui::Ui) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new("Direct Messages")
                    .size(15.0)
                    .strong()
                    .color(theme::TEXT),
            );
            let count = app.dm_conversations.len();
            ui.label(
                egui::RichText::new(format!(
                    "{count} conversation{}",
                    if count == 1 { "" } else { "s" }
                ))
                .size(11.0)
                .color(theme::TEXT_MUTED),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("+").clicked() {
                app.open_dm_modal();
            }
        });
    });
    ui.add_space(4.0);
    ui.separator();

    let profile_height = 54.0_f32;
    let list_height = (ui.available_height() - profile_height - 8.0).max(0.0);

    egui::ScrollArea::vertical()
        .max_height(list_height)
        .show(ui, |ui| {
            if app.dm_loading && app.dm_conversations.is_empty() {
                ui.label(
                    egui::RichText::new("Loading conversations…")
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                );
                return;
            }

            if app.dm_conversations.is_empty() {
                ui.label(
                    egui::RichText::new("No direct messages yet")
                        .size(12.0)
                        .strong()
                        .color(theme::TEXT_MUTED),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Click + to start a conversation by username.")
                        .size(11.0)
                        .color(theme::TEXT_FAINT),
                );
            } else {
                ui.label(
                    egui::RichText::new("RECENT")
                        .size(11.0)
                        .strong()
                        .color(theme::TEXT_FAINT),
                );
                ui.add_space(2.0);

                let peer = app.dm_peer();
                let self_id = app.user().map(|user| user.id);
                let mut open_dm: Option<uuid::Uuid> = None;
                for conversation in &app.dm_conversations {
                    let is_typing = |user_id: uuid::Uuid| app.is_typing(user_id);
                    let active = peer == Some(conversation.peer.id);
                    let response =
                        dm_conversation_row(ui, conversation, active, self_id, is_typing);
                    if response.clicked() {
                        open_dm = Some(conversation.peer.id);
                    }
                }
                if let Some(peer_id) = open_dm {
                    app.select_dm_peer(peer_id);
                }
            }

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("MEMBERS")
                    .size(11.0)
                    .strong()
                    .color(theme::TEXT_FAINT),
            );
            ui.add_space(2.0);

            let peer = app.dm_peer();
            let self_id = app.user().map(|user| user.id);
            let is_typing = |user_id: uuid::Uuid| app.is_typing(user_id);
            let online: Vec<GuildMember> = app
                .members
                .iter()
                .filter(|member| theme::is_online(member.status))
                .cloned()
                .collect();
            for member in &online {
                dm_row(ui, member, peer, self_id, is_typing);
            }

            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("OFFLINE")
                    .size(11.0)
                    .strong()
                    .color(theme::TEXT_FAINT),
            );
            ui.add_space(2.0);

            let offline: Vec<GuildMember> = app
                .members
                .iter()
                .filter(|member| !theme::is_online(member.status))
                .cloned()
                .collect();
            for member in &offline {
                dm_row(ui, member, peer, self_id, is_typing);
            }

            if app.members.is_empty() {
                ui.label(
                    egui::RichText::new("No members in this server yet.")
                        .size(12.0)
                        .color(theme::TEXT_FAINT),
                );
            }
        });

    ui.add_space(4.0);
    profile_bar(app, ui);
}

/// One conversation row: peer avatar, name, last-message preview and time.
fn dm_conversation_row(
    ui: &mut egui::Ui,
    conversation: &DmConversation,
    active: bool,
    self_id: Option<uuid::Uuid>,
    is_typing: impl Fn(uuid::Uuid) -> bool,
) -> egui::Response {
    let height = 42.0_f32;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let painter = ui.painter();

    if active || response.hovered() {
        painter.rect(rect, 4.0, theme::BG_HOVER, egui::Stroke::NONE);
    }

    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.add_space(8.0);
    theme::avatar(&mut row, &display_name(&conversation.peer), None, 22.0);
    row.add_space(6.0);
    row.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(theme::truncate(&display_name(&conversation.peer), 22))
                    .size(13.0)
                    .strong()
                    .color(theme::TEXT),
            );
            if let Some(last) = &conversation.last_message {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(relative_time(last.created_at))
                            .size(10.0)
                            .color(theme::TEXT_FAINT),
                    );
                });
            }
        });
        ui.horizontal(|ui| {
            if let Some(last) = &conversation.last_message {
                let prefix = if Some(last.sender_id) == self_id {
                    "You: "
                } else {
                    ""
                };
                ui.label(
                    egui::RichText::new(theme::truncate(&format!("{prefix}{}", last.content), 34))
                        .size(11.0)
                        .color(theme::TEXT_MUTED),
                );
            } else {
                ui.label(
                    egui::RichText::new("No messages yet")
                        .size(11.0)
                        .color(theme::TEXT_FAINT),
                );
            }
            if is_typing(conversation.peer.id) {
                ui.label(
                    egui::RichText::new("typing")
                        .size(10.0)
                        .color(theme::WARNING),
                );
            }
        });
    });

    response
        .clone()
        .on_hover_text(format!("@{}", conversation.peer.username));
    response
}

/// Compact relative timestamp for conversation previews.
fn relative_time(created: chrono::DateTime<chrono::Utc>) -> String {
    let delta = chrono::Utc::now() - created;
    if delta.num_seconds() < 60 {
        "now".to_string()
    } else if delta.num_minutes() < 60 {
        format!("{}m", delta.num_minutes())
    } else if delta.num_hours() < 24 {
        format!("{}h", delta.num_hours())
    } else if delta.num_days() == 1 {
        "Yesterday".to_string()
    } else {
        created
            .with_timezone(&chrono::Local)
            .format("%b %d")
            .to_string()
    }
}

fn dm_row(
    ui: &mut egui::Ui,
    member: &GuildMember,
    peer: Option<uuid::Uuid>,
    self_id: Option<uuid::Uuid>,
    is_typing: impl Fn(uuid::Uuid) -> bool,
) {
    let height = 28.0_f32;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let painter = ui.painter();

    if Some(member.user_id) == peer || response.hovered() {
        painter.rect(rect, 4.0, theme::BG_HOVER, egui::Stroke::NONE);
    }

    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.add_space(8.0);
    theme::avatar(&mut row, member.label(), Some(member.status), 22.0);
    row.add_space(6.0);
    row.label(
        egui::RichText::new(theme::truncate(member.label(), 22))
            .size(13.0)
            .color(theme::TEXT),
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

    response.on_hover_text(format!("@{}", member.handle()));
}

/// Draw the create-channel modal when it is open.
pub fn draw_channel_modal(app: &mut App, ctx: &egui::Context) {
    let Some(modal) = app.channel_modal.clone() else {
        return;
    };

    let mut draft = modal;
    let mut open = true;
    let mut close = false;
    let mut submit = false;

    egui::Window::new("Create channel")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_min_width(340.0);
            ui.add_space(6.0);

            ui.label(
                egui::RichText::new("Channel name")
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
            );
            ui.add(
                egui::TextEdit::singleline(&mut draft.name)
                    .hint_text("general")
                    .font(egui::TextStyle::Body)
                    .desired_width(f32::INFINITY),
            );

            ui.add_space(8.0);

            if let Some(error) = &draft.error {
                ui.label(egui::RichText::new(error).size(12.0).color(theme::DANGER));
            }

            ui.add_space(10.0);

            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    close = true;
                }

                if ui
                    .add_sized(
                        [110.0, 32.0],
                        egui::Button::new(egui::RichText::new("Create").strong()),
                    )
                    .clicked()
                {
                    submit = true;
                }
            });
        });

    if let Some(modal) = app.channel_modal.as_mut() {
        modal.name = draft.name.clone();
        modal.error = draft.error.clone();
    }

    if close || !open {
        app.channel_modal = None;
        return;
    }

    if submit {
        app.submit_channel_modal();
    }
}

/// Draw the "start a new direct message" modal when it is open. Typing a
/// username searches users over REST; picking a result opens the thread.
pub fn draw_dm_modal(app: &mut App, ctx: &egui::Context) {
    let Some(draft) = app.dm_modal.clone() else {
        return;
    };

    let mut draft = draft;
    let mut open = true;
    let mut close = false;
    let mut submit = false;
    let mut chosen: Option<User> = None;

    egui::Window::new("Start a new direct message")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_min_width(380.0);
            ui.add_space(6.0);

            ui.label(
                egui::RichText::new("Search users by username or display name")
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
            );
            ui.add_space(6.0);

            let response = ui.add(
                egui::TextEdit::singleline(&mut draft.query)
                    .hint_text("e.g. bob")
                    .font(egui::TextStyle::Body)
                    .desired_width(f32::INFINITY),
            );

            let enter =
                response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if enter {
                submit = true;
            }

            ui.add_space(8.0);

            if let Some(error) = &draft.error {
                ui.label(egui::RichText::new(error).size(12.0).color(theme::DANGER));
                ui.add_space(6.0);
            }

            if app.dm_loading {
                ui.label(
                    egui::RichText::new("Searching…")
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                );
            }

            ui.add_space(4.0);

            if draft.query.trim().is_empty() {
                ui.label(
                    egui::RichText::new("Start typing to see who you can message.")
                        .size(12.0)
                        .color(theme::TEXT_FAINT),
                );
            } else if app.dm_search.is_empty() && !app.dm_loading {
                ui.label(
                    egui::RichText::new("No users found")
                        .size(12.0)
                        .color(theme::TEXT_FAINT),
                );
            } else {
                for user in &app.dm_search {
                    let response = ui.selectable_label(
                        false,
                        egui::RichText::new(format!("{} (@{})", display_name(user), user.username))
                            .size(13.0),
                    );
                    if response.clicked() {
                        chosen = Some(user.clone());
                    }
                }
            }

            ui.add_space(10.0);

            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    close = true;
                }

                let can_submit = !draft.query.trim().is_empty() && !app.dm_loading;
                if ui
                    .add_sized(
                        [110.0, 32.0],
                        egui::Button::new(egui::RichText::new("Start").strong()),
                    )
                    .clicked()
                    && can_submit
                {
                    submit = true;
                }
            });
        });

    if let Some(modal) = app.dm_modal.as_mut() {
        modal.query = draft.query.clone();
        modal.error = draft.error.clone();
    }

    if close || !open {
        app.dm_modal = None;
        return;
    }

    if let Some(user) = chosen {
        app.dm_modal = None;
        app.start_dm_with(&user);
        return;
    }

    if submit {
        app.submit_dm_search();
    }
}
