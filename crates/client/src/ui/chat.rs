//! Center chat view: channel header, scrollable history, typing indicator and
//! the message input.

use discord_shared::models::User;
use eframe::egui;

use crate::app::App;
use crate::ui::theme;

/// Draw the center column.
pub fn draw(app: &mut App, ui: &mut egui::Ui) {
    if app.dm_mode() {
        draw_dm(app, ui);
        return;
    }

    if app.selected_guild().is_none() {
        empty_state(
            ui,
            "No server selected",
            "Choose a server in the rail, or create one with the + button.",
        );
        return;
    }

    let channel = app.selected_channel().cloned();

    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new("#")
                .size(18.0)
                .strong()
                .color(theme::TEXT),
        );

        match &channel {
            Some(channel) => {
                ui.label(
                    egui::RichText::new(&channel.name)
                        .size(16.0)
                        .strong()
                        .color(theme::TEXT),
                );
                if let Some(topic) = channel.topic.as_deref() {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(theme::truncate(topic, 90))
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                    );
                }
            }
            None => {
                ui.label(
                    egui::RichText::new("No channel selected")
                        .size(16.0)
                        .strong()
                        .color(theme::TEXT_MUTED),
                );
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(format!("{} members", app.members.len()))
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
            );
        });
    });
    ui.add_space(4.0);
    ui.separator();

    let input_height = 76.0_f32;
    let body_height = (ui.available_height() - input_height - 12.0).max(0.0);

    let channel_id = app.selected_channel;
    let loading = app.loading_channel;
    let follow = app.follow;

    ui.allocate_ui(egui::vec2(ui.available_width(), body_height), |ui| {
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if follow {
            // A large offset is clamped to the end of the content, which keeps
            // the latest message visible while the user has not scrolled up.
            scroll = scroll.scroll_offset(egui::vec2(0.0, 1_000_000.0));
        }

        scroll.show(ui, |ui| match channel_id.and_then(|id| app.channel(id)) {
            None => empty_state(
                ui,
                "No channel selected",
                "Choose a channel from the sidebar.",
            ),
            Some(channel) if loading == Some(channel.id) && app.messages.is_empty() => {
                empty_state(ui, "Loading messages", "Fetching the channel history…")
            }
            Some(channel) if app.messages.is_empty() => {
                empty_state(
                    ui,
                    "No messages yet",
                    &format!("Say hello in #{}.", channel.name),
                );
            }
            Some(channel) => draw_messages(ui, app, channel.id),
        });
    });

    ui.add_space(6.0);
    draw_typing(app, ui);
    draw_input(app, ui);
}

/// Render the message history in chronological order.
fn draw_messages(ui: &mut egui::Ui, app: &App, channel_id: uuid::Uuid) {
    let self_id = app.user().map(|user| user.id);
    let mut last_day = String::new();

    for message in &app.messages {
        if message.channel_id != channel_id {
            continue;
        }

        let day = theme::day_label(message.created_at);
        if day != last_day {
            last_day = day.clone();
            ui.add_space(4.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(&day)
                        .size(11.0)
                        .strong()
                        .color(theme::TEXT_FAINT),
                );
            });
            ui.add_space(4.0);
        }

        let member = app.member(message.author_id);
        let display_name: String = member
            .map(|member| member.label().to_string())
            .unwrap_or_else(|| "Unknown".to_string());
        let status = member.map(|member| member.status);
        let is_self = Some(message.author_id) == self_id;

        ui.horizontal(|ui| {
            ui.add_space(12.0);
            theme::avatar(ui, &display_name, status, 30.0);
            ui.add_space(10.0);

            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(&display_name)
                            .size(13.0)
                            .strong()
                            .color(if is_self { theme::ACCENT } else { theme::TEXT }),
                    );
                    ui.label(
                        egui::RichText::new(theme::timestamp(message.created_at))
                            .size(11.0)
                            .color(theme::TEXT_FAINT),
                    );
                    if message.is_edited() {
                        ui.label(
                            egui::RichText::new("edited")
                                .size(11.0)
                                .color(theme::TEXT_FAINT),
                        );
                    }
                    if is_self {
                        ui.label(
                            egui::RichText::new("you")
                                .size(10.0)
                                .color(theme::TEXT_FAINT),
                        );
                    }
                });

                ui.label(
                    egui::RichText::new(&message.content)
                        .size(14.0)
                        .color(theme::TEXT),
                );

                for attachment in &message.attachments {
                    ui.label(
                        egui::RichText::new(theme::truncate(attachment, 120))
                            .size(11.0)
                            .color(theme::TEXT_MUTED),
                    );
                }
            });
        });
        ui.add_space(6.0);
    }
}

fn draw_typing(app: &mut App, ui: &mut egui::Ui) {
    let names = app.typing_names();
    if names.is_empty() {
        return;
    }

    let text = match names.len() {
        1 => format!("{} is typing", names[0]),
        2 => format!("{} and {} are typing", names[0], names[1]),
        count => format!("{} and {} others are typing", names[0], count - 1),
    };

    let dots = ".".repeat((ui.input(|input| input.time) * 2.0) as usize % 4);

    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new(format!("{text}{dots}"))
                .size(12.0)
                .color(theme::TEXT_MUTED),
        );
    });
}

fn draw_input(app: &mut App, ui: &mut egui::Ui) {
    let Some(channel) = app.selected_channel().cloned() else {
        ui.label(
            egui::RichText::new("Select a channel to send messages.")
                .size(12.0)
                .color(theme::TEXT_FAINT),
        );
        return;
    };

    let frame = egui::Frame::group(ui.style())
        .fill(theme::BG_INPUT)
        .stroke(egui::Stroke::new(1.0_f32, theme::BORDER))
        .rounding(8.0);

    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(4.0);

            let edit = egui::TextEdit::singleline(&mut app.draft)
                .hint_text(format!("Message #{}", channel.name))
                .font(egui::TextStyle::Body)
                .desired_width(f32::INFINITY);
            let response = ui.add(edit);

            // Typing indicator: announce at most once every two seconds.
            let focused = response.has_focus();
            let length = app.draft.chars().count();
            if focused && length != app.draft_len {
                app.draft_len = length;
                let now = ui.input(|input| input.time);
                let due = app.last_typing_at.is_none_or(|last| now - last > 2.0);
                if due && !app.draft.trim().is_empty() {
                    app.last_typing_at = Some(now);
                    app.queue(crate::net::Command::Typing {
                        channel_id: channel.id.to_string(),
                    });
                }
            }

            let can_send = !app.draft.trim().is_empty();
            let send = ui.add_enabled(
                can_send,
                egui::Button::new(egui::RichText::new("Send").strong()),
            );

            let enter =
                response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let should_send = (enter || send.clicked()) && can_send;

            if should_send {
                let content = app.draft.trim().to_string();
                if content.chars().count() > app.max_message_length() {
                    let now = ui.input(|input| input.time);
                    app.notify(
                        &format!(
                            "Messages are limited to {} characters.",
                            app.max_message_length()
                        ),
                        now,
                    );
                } else {
                    app.queue(crate::net::Command::SendMessage {
                        channel_id: channel.id.to_string(),
                        content,
                    });
                    app.draft.clear();
                    app.draft_len = 0;
                    app.follow = true;
                    response.request_focus();
                }
            }
        });
    });
}

fn empty_state(ui: &mut egui::Ui, title: &str, body: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(48.0);
        ui.label(
            egui::RichText::new(title)
                .size(16.0)
                .strong()
                .color(theme::TEXT),
        );
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(body)
                .size(13.0)
                .color(theme::TEXT_MUTED),
        );
    });
}

/// Direct-message thread: the peer's profile header and the message history
/// fetched over `GET /api/dms/:peer_id`, with live updates over the gateway.
fn draw_dm(app: &mut App, ui: &mut egui::Ui) {
    let peer_id = app.dm_peer();
    let peer = peer_id.and_then(|_| app.dm_peer_user()).cloned();

    ui.horizontal(|ui| {
        ui.add_space(12.0);
        match &peer {
            Some(peer) => {
                theme::avatar(ui, &display_name(peer), None, 26.0);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(display_name(peer))
                            .size(16.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.label(
                        egui::RichText::new(format!("@{}", peer.username))
                            .size(12.0)
                            .color(theme::TEXT_MUTED),
                    );
                });
                ui.label(
                    egui::RichText::new("DIRECT MESSAGE")
                        .size(10.0)
                        .strong()
                        .color(theme::ACCENT),
                );
            }
            None => {
                ui.label(
                    egui::RichText::new("Direct Messages")
                        .size(18.0)
                        .strong()
                        .color(theme::TEXT),
                );
                ui.label(
                    egui::RichText::new("Pick a conversation or start a new one")
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                );
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if peer.is_some() {
                let count = app.dm_messages.len();
                ui.label(
                    egui::RichText::new(format!(
                        "{count} message{}",
                        if count == 1 { "" } else { "s" }
                    ))
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
                );
            }
        });
    });
    ui.add_space(4.0);
    ui.separator();

    let input_height = 76.0_f32;
    let body_height = (ui.available_height() - input_height - 12.0).max(0.0);

    ui.allocate_ui(egui::vec2(ui.available_width(), body_height), |ui| {
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if app.follow {
            scroll = scroll.scroll_offset(egui::vec2(0.0, 1_000_000.0));
        }

        scroll.show(ui, |ui| match peer_id {
            None => empty_state(
                ui,
                "No direct message selected",
                "Pick a conversation from the sidebar or start a new DM with someone.",
            ),
            Some(_) if app.dm_loading && app.dm_messages.is_empty() => {
                empty_state(ui, "Loading messages", "Fetching the conversation history…")
            }
            Some(_) if app.dm_messages.is_empty() => empty_state(
                ui,
                "No messages yet",
                "Say hello — this conversation is waiting for your first message.",
            ),
            Some(_) => draw_dm_messages(ui, app, peer.clone().expect("peer exists")),
        });
    });

    ui.add_space(6.0);
    match &peer {
        Some(peer) => {
            draw_dm_input(app, ui, peer);
        }
        None => {
            ui.label(
                egui::RichText::new("Select a direct message to start typing.")
                    .size(12.0)
                    .color(theme::TEXT_FAINT),
            );
        }
    }
}

/// Render the DM history in chronological order, grouping by day.
fn draw_dm_messages(ui: &mut egui::Ui, app: &App, peer: User) {
    let self_id = app.user().map(|user| user.id);
    let mut last_day = String::new();

    for message in &app.dm_messages {
        let day = theme::day_label(message.created_at);
        if day != last_day {
            last_day = day.clone();
            ui.add_space(4.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(&day)
                        .size(11.0)
                        .strong()
                        .color(theme::TEXT_FAINT),
                );
            });
            ui.add_space(4.0);
        }

        let is_self = Some(message.sender_id) == self_id;
        let name = if is_self {
            "You".to_string()
        } else if message.sender_id == peer.id {
            display_name(&peer)
        } else {
            "Unknown".to_string()
        };

        ui.horizontal(|ui| {
            ui.add_space(12.0);
            theme::avatar(ui, &name, None, 30.0);
            ui.add_space(10.0);

            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(&name)
                            .size(13.0)
                            .strong()
                            .color(if is_self { theme::ACCENT } else { theme::TEXT }),
                    );
                    ui.label(
                        egui::RichText::new(theme::timestamp(message.created_at))
                            .size(11.0)
                            .color(theme::TEXT_FAINT),
                    );
                    if is_self {
                        ui.label(
                            egui::RichText::new("you")
                                .size(10.0)
                                .color(theme::TEXT_FAINT),
                        );
                    }
                });

                ui.label(
                    egui::RichText::new(&message.content)
                        .size(14.0)
                        .color(theme::TEXT),
                );
            });
        });
        ui.add_space(6.0);
    }
}

/// Input for the open DM thread. Messages are sent over the gateway when the
/// socket is up (the worker falls back to REST otherwise).
fn draw_dm_input(app: &mut App, ui: &mut egui::Ui, peer: &User) {
    let frame = egui::Frame::group(ui.style())
        .fill(theme::BG_INPUT)
        .stroke(egui::Stroke::new(1.0_f32, theme::BORDER))
        .rounding(8.0);

    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(4.0);

            let edit = egui::TextEdit::singleline(&mut app.draft)
                .hint_text(format!(
                    "Message {} (@{})",
                    display_name(peer),
                    peer.username
                ))
                .font(egui::TextStyle::Body)
                .desired_width(f32::INFINITY);
            let response = ui.add(edit);

            let focused = response.has_focus();
            let length = app.draft.chars().count();
            if focused && length != app.draft_len {
                app.draft_len = length;
            }

            let can_send = !app.draft.trim().is_empty();
            let send = ui.add_enabled(
                can_send,
                egui::Button::new(egui::RichText::new("Send").strong()),
            );

            let enter =
                response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let should_send = (enter || send.clicked()) && can_send;

            if should_send {
                let content = app.draft.trim().to_string();
                if content.chars().count() > app.max_message_length() {
                    let now = ui.input(|input| input.time);
                    app.notify(
                        &format!(
                            "Messages are limited to {} characters.",
                            app.max_message_length()
                        ),
                        now,
                    );
                } else {
                    app.queue(crate::net::Command::SendDirectMessage {
                        recipient_id: peer.id.to_string(),
                        content,
                    });
                    app.draft.clear();
                    app.draft_len = 0;
                    app.follow = true;
                    response.request_focus();
                }
            }
        });
    });
}

/// The name a DM row should show: display name when set, otherwise username.
pub fn display_name(user: &User) -> String {
    if user.display_name.trim().is_empty() {
        user.username.clone()
    } else {
        user.display_name.clone()
    }
}
