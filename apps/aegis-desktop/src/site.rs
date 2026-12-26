//! The indicator at the start of the address bar, and its panel: what the
//! browser knows about the site, and what its pages may do.
//!
//! The indicator lives inside the address bar pill (see `view.rs`): a thin
//! lock, an information mark, or a small "Not secure" pill. The panel opens
//! right below it (DESIGN.md section 5.4).

use aegis_core::{Origin, Site, SiteSettings, UnixMillis, Url};
use aegis_page::{PageError, PermissionState, PermissionType, Session, SiteUsage};
use eframe::egui::{
    Align, Align2, Color32, FontId, Layout, Popup, PopupCloseBehavior, RichText, Sense, Stroke, Ui,
    vec2,
};

use crate::address::{is_insecure, short_text};
use crate::history::Step;
use crate::icons::{Icon, draw_icon};
use crate::library::{amounts, count};
use crate::tab::{Shared, Tab};
use crate::theme::{BODY_SIZE, CAPTION_SIZE, HEADING_SIZE, ICON_STROKE, Palette};

const WIDTH: f32 = 340.0;
const MAX_HOST_CHARS: usize = 80;
/// Hosts of trackers that the panel names.
const MAX_HOSTS: usize = 5;

/// What the user wants to change.
enum Change {
    Settings(SiteSettings),
    DeleteData,
}

impl Tab {
    /// The site indicator inside the address bar, with its panel. Drawn
    /// even when there is nothing to open a panel for (empty or local
    /// pages get a quiet information mark).
    pub fn show_site_indicator(&mut self, ui: &mut Ui, shared: &Shared) {
        let palette = shared.palette();
        let shown_site = self
            .current_url()
            .and_then(|url| Site::from_url(url).map(|site| (url.clone(), site)));
        let Some((url, site)) = shown_site else {
            let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            draw_icon(
                ui.painter(),
                Icon::Info,
                rect.center(),
                0.9,
                Stroke::new(ICON_STROKE, palette.text_muted),
            );
            return;
        };
        let insecure = is_insecure(&url);
        let width = if insecure { 78.0 } else { 24.0 };
        let (rect, response) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
        let response = response.on_hover_text("About this site");
        if insecure {
            let painter = ui.painter();
            painter.rect_filled(rect, 6.0, palette.danger_bg);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Not secure",
                FontId::proportional(CAPTION_SIZE),
                palette.danger,
            );
        } else {
            let icon = if url.scheme() == "https" {
                Icon::Lock
            } else {
                Icon::Info
            };
            let color = if response.hovered() && url.scheme() == "https" {
                palette.safe
            } else {
                palette.text_secondary
            };
            draw_icon(
                ui.painter(),
                icon,
                rect.center(),
                0.95,
                Stroke::new(ICON_STROKE, color),
            );
        }
        let popup = Popup::from_toggle_button_response(&response)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        if !popup.is_open() {
            self.asks_deletion = false;
        }
        let change = popup.show(|ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 8.0;
            self.show_panel(ui, &shared.session, &url, &site, palette)
        });
        let Some(change) = change.and_then(|shown| shown.inner) else {
            return;
        };
        let result = match change {
            Change::Settings(settings) => {
                let result = shared.session.set_site_settings(&site, settings);
                if result.is_ok() {
                    self.go(shared, Step::RELOAD);
                }
                result
            }
            Change::DeleteData => {
                self.storage.clear(Some(site.host()));
                shared.session.delete_stored_data(&site)
            }
        };
        if let Err(error) = result {
            self.notice = Some(format!("This could not be changed: {error}"));
        }
    }

    fn show_panel(
        &mut self,
        ui: &mut Ui,
        session: &Session,
        url: &Url,
        site: &Site,
        palette: Palette,
    ) -> Option<Change> {
        let host = short_text(url.host_str().unwrap_or_default(), MAX_HOST_CHARS);
        ui.label(
            RichText::new(host)
                .size(HEADING_SIZE)
                .strong()
                .color(palette.text_primary),
        );
        let (text, color) = connection(url, palette);
        ui.label(RichText::new(text).size(BODY_SIZE).color(color));
        ui.separator();

        let known = (session.site_settings(site), session.site_usage(site));
        let (settings, usage) = match known {
            (Ok(settings), Ok(usage)) => (settings, usage),
            (Err(error), _) | (_, Err(error)) => {
                show_error(ui, &error, palette);
                return None;
            }
        };
        let mut change = show_switches(ui, site, settings, palette);
        show_permissions(ui, session, url, site, palette);
        if let Some(shown) = &self.shown {
            for (hosts, singular, plural) in [
                (shown.blocked.hosts(), "request blocked", "requests blocked"),
                (
                    shown.blocked.filtered_hosts(),
                    "request blocked by a filter rule",
                    "requests blocked by filter rules",
                ),
            ] {
                let (summary, hosts) = blocked_parts(&hosts, singular, plural);
                if !summary.is_empty() {
                    ui.label(
                        RichText::new(summary)
                            .size(BODY_SIZE)
                            .color(palette.text_secondary),
                    );
                    if !hosts.is_empty() {
                        ui.label(
                            RichText::new(hosts)
                                .size(CAPTION_SIZE)
                                .color(palette.text_muted),
                        );
                    }
                }
            }
            if !shown.refused.is_empty() {
                ui.separator();
                ui.label(
                    RichText::new(refused_text(&shown.refused))
                        .size(CAPTION_SIZE)
                        .color(palette.text_secondary),
                );
            }
        }
        ui.separator();
        if self.show_stored(ui, usage, palette) {
            change = Some(Change::DeleteData);
        }
        change
    }

    /// What the site stores. Returns whether the user deletes it.
    fn show_stored(&mut self, ui: &mut Ui, usage: SiteUsage, palette: Palette) -> bool {
        let stored = amounts(&SiteUsage {
            visits: 0,
            choices: 0,
            ..usage
        });
        let mut is_deleted = false;
        if stored.is_empty() {
            self.asks_deletion = false;
            ui.label(
                RichText::new("No data stored by this site")
                    .size(BODY_SIZE)
                    .color(palette.text_muted),
            );
            return false;
        }
        ui.horizontal(|ui| {
            if self.asks_deletion {
                ui.label(
                    RichText::new("Sign out and delete site data?")
                        .size(BODY_SIZE)
                        .color(palette.danger),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Right-to-left: the first button added is the
                    // rightmost, so Delete sits at the right edge and
                    // Cancel to its left, away from where "Delete…"
                    // was — a double click still deletes nothing.
                    if crate::theme::filled_button(ui, "Delete", palette.danger, true).clicked() {
                        self.asks_deletion = false;
                        is_deleted = true;
                    }
                    if ui.button("Cancel").clicked() {
                        self.asks_deletion = false;
                    }
                });
            } else {
                ui.label(
                    RichText::new(stored)
                        .size(BODY_SIZE)
                        .color(palette.text_secondary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Delete…").clicked() {
                        self.asks_deletion = true;
                    }
                });
            }
        });
        is_deleted
    }
}

fn show_error(ui: &mut Ui, error: &PageError, palette: Palette) {
    ui.label(
        RichText::new(format!("The settings could not be read: {error}")).color(palette.danger),
    );
}

fn show_switches(
    ui: &mut Ui,
    site: &Site,
    mut settings: SiteSettings,
    palette: Palette,
) -> Option<Change> {
    let before = settings;
    let host = short_text(site.host(), MAX_HOST_CHARS);
    ui.label(
        RichText::new(format!("All pages of {host}"))
            .size(CAPTION_SIZE)
            .color(palette.text_muted),
    );
    ui.checkbox(&mut settings.scripts, "JavaScript");
    ui.checkbox(&mut settings.cookies, "Cookies and stored data");
    ui.checkbox(&mut settings.blocks_trackers, "Block trackers");
    (settings != before).then_some(Change::Settings(settings))
}

/// What this origin may do only with the user's agreement. Everything is
/// denied until allowed here; revoking records the refusal. The browser
/// has no device behind these yet, so allowing one only changes what the
/// page is told ("unavailable" instead of "denied"). Changed choices are
/// re-read before the page's next interaction, so revoking stops a grant
/// without reloading the page. "Allow" keeps the grant until revoked;
/// "Allow for a day" expires it after 24 hours.
fn show_permissions(ui: &mut Ui, session: &Session, url: &Url, site: &Site, palette: Palette) {
    ui.label(
        RichText::new("Permissions of this page")
            .size(CAPTION_SIZE)
            .color(palette.text_muted),
    );
    let origin = Origin::from_url(url);
    let labels = [
        "Camera",
        "Microphone",
        "Location",
        "Notifications",
        "Read the clipboard",
        "Write the clipboard",
    ];
    for (permission, name) in PermissionType::ALL.into_iter().zip(labels) {
        let granted = match session.permission_state(site, &origin, permission) {
            Ok(Some(PermissionState::Granted)) => true,
            Ok(_) => false,
            Err(error) => {
                show_error(ui, &error, palette);
                false
            }
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(name)
                    .size(BODY_SIZE)
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new(if granted { "allowed" } else { "denied" })
                    .size(CAPTION_SIZE)
                    .color(palette.text_muted),
            );
            if granted {
                if ui.button("Revoke").clicked()
                    && let Err(error) = session.revoke_permission(site, &origin, permission)
                {
                    show_error(ui, &error, palette);
                }
            } else {
                if ui.button("Allow").clicked()
                    && let Err(error) =
                        session.grant_permission(site, &origin, permission, None)
                {
                    show_error(ui, &error, palette);
                }
                if ui.button("Allow for a day").clicked() {
                    let until = UnixMillis::now().saturating_add_secs(24 * 60 * 60);
                    if let Err(error) =
                        session.grant_permission(site, &origin, permission, Some(until))
                    {
                        show_error(ui, &error, palette);
                    }
                }
            }
        });
    }
}

fn connection(url: &Url, palette: Palette) -> (&'static str, Color32) {
    if url.scheme() == "https" {
        ("Encrypted connection (HTTPS)", palette.safe)
    } else if is_insecure(url) {
        ("Connection is not encrypted", palette.danger)
    } else {
        (
            "This page comes from your own computer",
            palette.text_secondary,
        )
    }
}

/// How many tracker requests were blocked, and the busiest hosts,
/// as two lines: the summary, then the names joined.
fn blocked_parts(hosts: &[(String, u32)], singular: &str, plural: &str) -> (String, String) {
    let total: u64 = hosts.iter().map(|(_, count)| u64::from(*count)).sum();
    if total == 0 {
        return (String::new(), String::new());
    }
    let mut hosts: Vec<_> = hosts.iter().collect();
    hosts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let names: Vec<_> = hosts
        .iter()
        .take(MAX_HOSTS)
        .map(|(host, _)| short_text(host, MAX_HOST_CHARS))
        .collect();
    let mut names = names.join(", ");
    if let Some(more @ 1..) = hosts.len().checked_sub(MAX_HOSTS) {
        names.push_str(&format!(", and {more} more"));
    }
    (count(total, singular, plural), names)
}

/// How often a page asked for trackers, and for which ones, as one line.
#[cfg(test)]
fn blocked_text(hosts: &[(String, u32)]) -> String {
    let (summary, names) = blocked_parts(hosts, "request blocked", "requests blocked");
    if summary.is_empty() {
        String::new()
    } else {
        format!("{summary}: {names}")
    }
}

fn refused_text(permissions: &[PermissionType]) -> String {
    let names: Vec<_> = permissions
        .iter()
        .map(|permission| match permission {
            PermissionType::Camera => "your camera",
            PermissionType::Microphone => "your microphone",
            PermissionType::Geolocation => "your location",
            PermissionType::Notifications => "sending notifications",
            PermissionType::ClipboardRead => "reading the clipboard",
            PermissionType::ClipboardWrite => "changing the clipboard",
        })
        .collect();
    format!(
        "The page asked for {}. This was refused.",
        names.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::LIGHT;

    #[test]
    fn the_panel_tells_what_happened() {
        assert_eq!(blocked_text(&[]), "");
        let hosts: Vec<_> = (1..8)
            .map(|count| (format!("{count}.example"), count))
            .collect();
        assert_eq!(blocked_text(&hosts[..1]), "1 request blocked: 1.example");
        assert_eq!(
            blocked_text(&hosts),
            "28 requests blocked: 7.example, 6.example, 5.example, 4.example, 3.example, \
             and 2 more"
        );
        let (summary, names) = blocked_parts(&hosts, "request blocked", "requests blocked");
        assert_eq!(summary, "28 requests blocked");
        assert!(!names.is_empty());
        let text = refused_text(&[PermissionType::Camera, PermissionType::Geolocation]);
        assert!(text.starts_with("The page asked for your camera, your location. "));
        for (url, is_danger) in [
            ("https://a.example/", false),
            ("http://a.example/", true),
            ("http://localhost:8000/", false),
        ] {
            let color = connection(&Url::parse(url).unwrap(), LIGHT).1;
            assert_eq!(color == LIGHT.danger, is_danger, "{url}");
        }
        assert_eq!(
            connection(&Url::parse("https://a.example/").unwrap(), LIGHT).0,
            "Encrypted connection (HTTPS)"
        );
    }
}
