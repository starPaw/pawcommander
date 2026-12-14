//! User-assigned labels for SFTP routes. These never affect authentication or file operations.
use super::actions::Action;
use crate::i18n::text;
use crate::theme::{paint_focus, Palette};
use crate::vfs::{Endpoint, Location};
use eframe::egui::{self, Color32, Stroke};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::Ipv6Addr;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) enum Environment {
    Production,
    Staging,
    Development,
}

impl Environment {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Production => text!("Продакшен"),
            Self::Staging => text!("Стейджинг"),
            Self::Development => text!("Разработка"),
        }
    }

    fn short(self) -> &'static str {
        match self {
            Self::Production => "PROD",
            Self::Staging => "STG",
            Self::Development => "DEV",
        }
    }

    pub(super) fn color(self, colors: Palette) -> Color32 {
        match self {
            Self::Production => colors.error,
            Self::Staging => colors.yellow,
            Self::Development => colors.success,
        }
    }
}

// Store only routing coordinates. Neither endpoint key paths nor remote paths are part of a label.
#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
struct Authority {
    host: String,
    port: u16,
    user: String,
}

impl Authority {
    fn new(host: &str, port: u16, user: &str) -> Self {
        let address = host
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
            .unwrap_or(host);
        let host = address
            .parse::<Ipv6Addr>()
            .map_or_else(|_| host.to_ascii_lowercase(), |ip| ip.to_string());
        Self {
            host,
            port,
            user: user.into(),
        }
    }
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub(super) struct Route {
    server: Authority,
    via: Option<Authority>,
}

impl From<&Endpoint> for Route {
    fn from(endpoint: &Endpoint) -> Self {
        Self {
            server: Authority::new(&endpoint.host, endpoint.port, &endpoint.user),
            via: endpoint
                .jump
                .as_deref()
                .map(|jump| Authority::new(&jump.host, jump.port, &jump.user)),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Assignments(BTreeMap<Route, Environment>);

impl Assignments {
    pub(super) fn get(&self, location: &Location) -> Option<Environment> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&Route::from(location.sftp_endpoint()?)).copied()
    }

    pub(super) fn set(&mut self, route: Route, value: Option<Environment>) {
        if let Some(environment) = value {
            self.0.insert(route, environment);
        } else {
            self.0.remove(&route);
        }
    }
}

pub(super) fn menu(
    ui: &mut egui::Ui,
    tab: u64,
    location: &Location,
    current: Option<Environment>,
    access: &crate::vfs::sftp_access::Access,
    actions: &mut Vec<Action>,
) {
    let Some(endpoint) = location.sftp_endpoint() else {
        return;
    };
    let colors = Palette::from_ctx(ui.ctx());
    let accent = current.map_or(colors.muted, |env| env.color(colors));
    let caption = text!("Окружение SFTP");
    let label = current.map_or(caption, Environment::label);
    let compact = ui.available_width() < 220.0;
    let (title, size) = if compact {
        (current.map_or("SFTP", Environment::short), 10.0)
    } else {
        (current.map_or("SFTP", Environment::label), 12.0)
    };
    let text =
        ui.painter()
            .layout_no_wrap(title.into(), egui::FontId::proportional(size), colors.ink);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(text.size().x + if compact { 5.0 } else { 12.0 }, 22.0),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let tint = if response.hovered() { 0.26 } else { 0.13 };
    ui.painter().rect(
        rect,
        5,
        colors.bg.lerp_to_gamma(accent, tint),
        Stroke::new(1.0, accent),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - text.size() * 0.5, text, colors.ink);
    paint_focus(ui, &response, 5);
    // Switching tabs or servers must never redirect an open menu to another route.
    egui::Popup::menu(&response)
        .id(response.id.with((tab, endpoint)))
        .width(240.0)
        .show(|ui| {
            ui.strong(caption);
            ui.add(egui::Label::new(location.with_sftp_route_label(endpoint.label())).wrap());
            ui.separator();
            for choice in [
                Some(Environment::Production),
                Some(Environment::Staging),
                Some(Environment::Development),
                None,
            ] {
                let name = choice.map_or(text!("Снять метку"), Environment::label);
                let option = ui.add_enabled(
                    choice.is_some() || current.is_some(),
                    egui::Button::selectable(choice.is_some() && choice == current, name),
                );
                if option.clicked() {
                    actions.push(Action::SetSftpEnvironment(Route::from(endpoint), choice));
                    ui.close();
                }
            }
            super::sftp_access::menu(ui, endpoint, access, actions);
        });
    response.on_hover_text(if current.is_some() {
        format!("{caption} · {label}")
    } else {
        caption.into()
    });
    if access.restricted(endpoint) {
        super::sftp_access::badge(ui, compact);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::ContextExt;
    use crate::vfs::JumpHost;

    #[test]
    fn sftp_environment_follows_the_route_without_recording_keys_or_paths() {
        let endpoint = Endpoint {
            host: "Server.Example".into(),
            user: "User".into(),
            port: 2202,
            key: Some("/SECRET_TARGET".into()),
            jump: Some(Box::new(JumpHost {
                host: "[2001:0db8::1]".into(),
                user: "jump".into(),
                port: 22,
                key: Some("/SECRET_JUMP".into()),
            })),
        };
        let mut assignments = Assignments::default();
        assignments.set(Route::from(&endpoint), Some(Environment::Production));
        let encoded = ron::to_string(&assignments).unwrap();
        assert!(!encoded.contains("SECRET"));
        let restored: Assignments = ron::from_str(&encoded).unwrap();
        let lookup = |endpoint| {
            restored.get(&Location::Sftp {
                endpoint,
                path: "/changed".into(),
            })
        };
        let mut same = endpoint.clone();
        same.host = "server.example".into();
        same.key = None;
        let hop = same.jump.as_mut().unwrap();
        hop.host = "2001:db8::1".into();
        hop.key = None;
        assert_eq!(lookup(same), Some(Environment::Production));
        for change in 0..7 {
            let mut other = endpoint.clone();
            match change {
                0 => other.host = "another.example".into(),
                1 => other.user = "user".into(),
                2 => other.port += 1,
                3 => other.jump = None,
                4 => other.jump.as_mut().unwrap().host = "2001:db8::2".into(),
                5 => other.jump.as_mut().unwrap().user = "other".into(),
                _ => other.jump.as_mut().unwrap().port += 1,
            }
            assert_eq!(lookup(other), None, "route component {change}");
        }
        assert_eq!(restored.get(&Location::Local("/changed".into())), None);
    }

    #[test]
    fn sftp_environment_labels_survive_narrow_panes_and_all_themes() {
        use crate::theme::Theme;
        let ctx = egui::Context::default();
        let location = Location::Sftp {
            endpoint: Endpoint {
                host: "server.invalid".into(),
                user: "deploy".into(),
                port: 22,
                key: None,
                jump: None,
            },
            path: "/app".into(),
        };
        let environments = [
            Environment::Production,
            Environment::Staging,
            Environment::Development,
        ];
        for theme in [
            Theme::Latte,
            Theme::Frappe,
            Theme::Macchiato,
            Theme::Mocha,
            Theme::System,
        ] {
            for contrast in [false, true] {
                theme.apply(&ctx, contrast);
                for width in [140.0, 480.0] {
                    let output = ctx.run_test_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 200.0),
                            )),
                            ..Default::default()
                        },
                        |ui| {
                            for (index, environment) in environments.into_iter().enumerate() {
                                menu(
                                    ui,
                                    index as u64,
                                    &location,
                                    Some(environment),
                                    &Default::default(),
                                    &mut Vec::new(),
                                );
                            }
                        },
                    );
                    let palette = Palette::from_ctx(&ctx);
                    let mut accents = std::collections::HashSet::new();
                    for environment in environments {
                        let label = if width < 220.0 {
                            environment.short()
                        } else {
                            environment.label()
                        };
                        let accent = environment.color(palette);
                        assert_ne!(accent, palette.bg);
                        assert!(accents.insert(accent));
                        assert!(output.shapes.iter().any(|shape| matches!(
                            &shape.shape, egui::Shape::Text(text) if text.galley.text() == label && text.pos.x + text.galley.size().x <= width
                        )), "Missing {label} at {width} in {theme:?}");
                        assert!(output.shapes.iter().any(|shape| matches!(
                            &shape.shape, egui::Shape::Rect(rect) if rect.stroke.color == accent && rect.stroke.width > 0.0
                        )));
                    }
                }
            }
        }
    }
}
