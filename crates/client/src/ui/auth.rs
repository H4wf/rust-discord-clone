//! Auth screen: login/register tabs, server URL configuration and errors.

use eframe::egui;

use crate::app::{App, AuthTab};
use crate::ui::theme;

/// Draw the signed-out screen.
pub fn draw(app: &mut App, ctx: &egui::Context) {
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(36.0);
            draw_logo(ui);
            ui.add_space(14.0);
            ui.label(
                egui::RichText::new("Discord Clone")
                    .size(28.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.label(
                egui::RichText::new("Sign in to your server")
                    .size(14.0)
                    .color(theme::TEXT_MUTED),
            );
            ui.add_space(22.0);

            draw_card(app, ui);

            ui.add_space(14.0);
            ui.label(
                egui::RichText::new("Local demo server · http://127.0.0.1:3000")
                    .size(11.0)
                    .color(theme::TEXT_FAINT),
            );
        });
    });
}

fn draw_logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect(rect, 12.0, theme::ACCENT, egui::Stroke::NONE);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "D",
        egui::FontId::proportional(26.0),
        egui::Color32::WHITE,
    );
}

fn draw_card(app: &mut App, ui: &mut egui::Ui) {
    let frame = egui::Frame::group(ui.style())
        .fill(theme::BG_ELEVATED)
        .stroke(egui::Stroke::new(1.0_f32, theme::BORDER))
        .rounding(12.0);

    frame.show(ui, |ui| {
        ui.set_min_width(400.0);
        ui.add_space(14.0);

        let login_clicked = ui
            .selectable_label(app.auth.tab == AuthTab::Login, "Login")
            .clicked();
        let register_clicked = ui
            .selectable_label(app.auth.tab == AuthTab::Register, "Create account")
            .clicked();

        if login_clicked {
            app.auth.tab = AuthTab::Login;
            app.auth.error = None;
        }
        if register_clicked {
            app.auth.tab = AuthTab::Register;
            app.auth.error = None;
        }

        ui.add_space(12.0);

        ui.label(
            egui::RichText::new("Server URL")
                .size(12.0)
                .color(theme::TEXT_MUTED),
        );
        ui.add(
            egui::TextEdit::singleline(&mut app.auth.server_url)
                .hint_text("http://127.0.0.1:3000")
                .font(egui::TextStyle::Body)
                .desired_width(f32::INFINITY),
        );
        ui.label(
            egui::RichText::new("HTTP base URL; the WebSocket endpoint is derived from it.")
                .size(11.0)
                .color(theme::TEXT_FAINT),
        );
        ui.add_space(10.0);

        draw_error(app, ui);
        ui.add_space(6.0);

        match app.auth.tab {
            AuthTab::Login => {
                text_field(
                    ui,
                    "Email or username",
                    &mut app.auth.identifier,
                    "you@example.com",
                    false,
                );
                text_field(
                    ui,
                    "Password",
                    &mut app.auth.password,
                    "Your password",
                    true,
                );
            }
            AuthTab::Register => {
                text_field(ui, "Username", &mut app.auth.username, "rustacean", false);
                text_field(ui, "Email", &mut app.auth.email, "you@example.com", false);
                text_field(
                    ui,
                    "Display name (optional)",
                    &mut app.auth.display_name,
                    "Rustacean",
                    false,
                );
                text_field(
                    ui,
                    "Password",
                    &mut app.auth.password,
                    "At least 8 characters",
                    true,
                );
            }
        }

        ui.add_space(10.0);

        let busy = app.auth.busy;
        let label = match app.auth.tab {
            AuthTab::Login => {
                if busy {
                    "Signing in…"
                } else {
                    "Login"
                }
            }
            AuthTab::Register => {
                if busy {
                    "Creating account…"
                } else {
                    "Create account"
                }
            }
        };

        let button = egui::Button::new(egui::RichText::new(label).strong().size(15.0));
        if ui.add_enabled(!busy, button).clicked() {
            app.submit_auth();
        }
    });
}

fn draw_error(app: &mut App, ui: &mut egui::Ui) {
    let Some(error) = app.auth.error.clone() else {
        return;
    };

    let frame = egui::Frame::none()
        .fill(theme::DANGER.gamma_multiply(0.18))
        .stroke(egui::Stroke::new(1.0_f32, theme::DANGER))
        .rounding(6.0);

    frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width() - 8.0);
        ui.label(egui::RichText::new(error).size(12.5).color(theme::TEXT));
    });
}

fn text_field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str, password: bool) {
    ui.label(
        egui::RichText::new(label)
            .size(12.0)
            .color(theme::TEXT_MUTED),
    );

    let mut edit = egui::TextEdit::singleline(value)
        .hint_text(hint)
        .font(egui::TextStyle::Body)
        .desired_width(f32::INFINITY);

    if password {
        edit = edit.password(true);
    }

    ui.add(edit);
    ui.add_space(6.0);
}
