//! The panel of the site that a tab shows: what the browser knows about it, and what
//! its pages may do.

use aegis_core::{Site, SiteSettings, Url};
use aegis_page::{PageError, PermissionType, Session, SiteUsage};
use eframe::egui::{
    Align, Color32, Layout, Popup, PopupCloseBehavior, Response, RichText, Ui, vec2,
};

use crate::address::{is_insecure, short_text};
use crate::history::Step;
use crate::icons::{Icon, icon_button};
use crate::library::{amounts, count};
use crate::tab::{Shared, Tab};

const WIDTH: f32 = 330.0;
const MAX_HOST_CHARS: usize = 80;
/// Hosts of trackers that the panel names.
const MAX_HOSTS: usize = 5;

const GRAY: Color32 = Color32::from_gray(95);
const RED: Color32 = Color32::from_rgb(176, 32, 32);

/// What the user wants to change.
enum Change {
    Settings(SiteSettings),
    DeleteData,
}

impl Tab {
    /// The button at the start of the address bar, with its panel.
    pub fn show_site(&mut self, ui: &mut Ui, shared: &Shared) {
        let Some(url) = self.current_url().cloned() else {
            return;
        };
        let Some(site) = Site::from_url(&url) else {
            return;
        };
        let button = site_button(ui, &url);
        let popup = Popup::from_toggle_button_response(&button)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        if !popup.is_open() {
            self.asks_deletion = false;
        }
        let change = popup.show(|ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 6.0;
            self.show_panel(ui, &shared.session, &url, &site)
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
    ) -> Option<Change> {
        let host = short_text(url.host_str().unwrap_or_default(), MAX_HOST_CHARS);
        ui.label(RichText::new(host).size(16.0).strong());
        let (text, color) = connection(url);
        ui.label(RichText::new(text).color(color));
        ui.separator();

        let known = (session.site_settings(site), session.site_usage(site));
        let (settings, usage) = match known {
            (Ok(settings), Ok(usage)) => (settings, usage),
            (Err(error), _) | (_, Err(error)) => {
                show_error(ui, &error);
                return None;
            }
        };
        let mut change = show_switches(ui, site, settings);
        if let Some(shown) = &self.shown {
            let blocked = blocked_text(&shown.blocked.hosts());
            if !blocked.is_empty() {
                ui.label(RichText::new(blocked).color(GRAY));
            }
            if !shown.refused.is_empty() {
                ui.separator();
                ui.label(RichText::new(refused_text(&shown.refused)).color(GRAY));
            }
        }
        ui.separator();
        if self.show_stored(ui, usage) {
            change = Some(Change::DeleteData);
        }
        change
    }

    /// What the site stores. Returns whether the user deletes it.
    fn show_stored(&mut self, ui: &mut Ui, usage: SiteUsage) -> bool {
        let stored = amounts(&SiteUsage {
            visits: 0,
            choices: 0,
            ..usage
        });
        let mut is_deleted = false;
        ui.horizontal(|ui| {
            if stored.is_empty() {
                self.asks_deletion = false;
                ui.label(RichText::new("The site stores nothing").color(GRAY));
                return;
            }
            let text = if self.asks_deletion {
                RichText::new("Delete it? This signs you out.").color(RED)
            } else {
                RichText::new(stored)
            };
            ui.label(text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.asks_deletion {
                    // They are not at the place of the button before, so that a double
                    // click deletes nothing.
                    if ui.button("Cancel").clicked() {
                        self.asks_deletion = false;
                    }
                    if ui.button("Delete").clicked() {
                        self.asks_deletion = false;
                        is_deleted = true;
                    }
                } else if ui.button("Delete…").clicked() {
                    self.asks_deletion = true;
                }
            });
        });
        is_deleted
    }
}

fn site_button(ui: &mut Ui, url: &Url) -> Response {
    let name = "About this site";
    if is_insecure(url) {
        let text = RichText::new("Not secure").color(RED);
        let button = eframe::egui::Button::new(text).min_size(vec2(32.0, 30.0));
        return ui.add(button).on_hover_text(name);
    }
    let icon = if url.scheme() == "https" {
        Icon::Lock
    } else {
        Icon::Info
    };
    icon_button(ui, icon, true, name)
}

fn show_error(ui: &mut Ui, error: &PageError) {
    ui.label(RichText::new(format!("The settings could not be read: {error}")).color(RED));
}

fn show_switches(ui: &mut Ui, site: &Site, mut settings: SiteSettings) -> Option<Change> {
    let before = settings;
    let host = short_text(site.host(), MAX_HOST_CHARS);
    ui.label(RichText::new(format!("All pages of {host}")).color(GRAY));
    ui.checkbox(&mut settings.scripts, "JavaScript");
    ui.checkbox(&mut settings.cookies, "Cookies and stored data");
    ui.checkbox(&mut settings.blocks_trackers, "Block trackers");
    (settings != before).then_some(Change::Settings(settings))
}

fn connection(url: &Url) -> (&'static str, Color32) {
    if url.scheme() == "https" {
        ("The connection is encrypted", GRAY)
    } else if is_insecure(url) {
        let text = "Not secure: others can read and change what you see and send here";
        (text, RED)
    } else {
        ("This page comes from your own computer", GRAY)
    }
}

/// How often a page asked for trackers, and for which ones.
fn blocked_text(hosts: &[(String, u32)]) -> String {
    let total: u64 = hosts.iter().map(|(_, count)| u64::from(*count)).sum();
    if total == 0 {
        return String::new();
    }
    let mut hosts: Vec<_> = hosts.iter().collect();
    hosts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let names: Vec<_> = hosts
        .iter()
        .take(MAX_HOSTS)
        .map(|(host, _)| short_text(host, MAX_HOST_CHARS))
        .collect();
    let mut text = count(total, "request blocked: ", "requests blocked: ");
    text.push_str(&names.join(", "));
    if let Some(more @ 1..) = hosts.len().checked_sub(MAX_HOSTS) {
        text.push_str(&format!(", and {more} more"));
    }
    text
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
        "The page asked for {}. This was refused, as this browser never allows it.",
        names.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let text = refused_text(&[PermissionType::Camera, PermissionType::Geolocation]);
        assert!(text.starts_with("The page asked for your camera, your location. "));
        for (url, is_red) in [
            ("https://a.example/", false),
            ("http://a.example/", true),
            ("http://localhost:8000/", false),
        ] {
            let color = connection(&Url::parse(url).unwrap()).1;
            assert_eq!(color == RED, is_red, "{url}");
        }
    }
}
