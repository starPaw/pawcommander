use super::{session::Session, Command, Frame, Metadata, Mode, Snapshot, State};
use crate::{
    file_error::{MediaAction, MediaError},
    i18n::{file_error, text},
    icons::{self, Icon},
    operations::{Cancellation, TransferError},
    preview::{metadata, source::Target},
    theme::{paint_focus, Palette},
};
use eframe::egui;
use std::{
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub(in crate::preview) struct Player {
    target: Target,
    controller: Option<Controller>,
    state: State,
    metadata: Metadata,
    error: Option<TransferError>,
    texture: Option<egui::TextureHandle>,
    seek_widget: Option<egui::Id>,
    dragging_to: Option<f64>,
    seek: Option<(u64, f64)>,
    button: Option<(u64, bool)>,
    ticket: u64,
}

impl Player {
    pub(in crate::preview) fn new(target: Target) -> Self {
        Self {
            target,
            controller: None,
            state: State::default(),
            metadata: Metadata::default(),
            error: None,
            texture: None,
            seek_widget: None,
            dragging_to: None,
            seek: None,
            button: None,
            ticket: 0,
        }
    }

    pub(in crate::preview) fn seek_focused(&self, ctx: &egui::Context) -> bool {
        self.seek_widget
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
    }

    pub(in crate::preview) fn show(&mut self, ui: &mut egui::Ui, cancel: &Cancellation) {
        if self.controller.is_none() && self.error.is_none() {
            match Controller::start(self.target.clone(), cancel.clone(), ui.ctx()) {
                Ok(controller) => self.controller = Some(controller),
                Err(error) => self.error = Some(error),
            }
        }
        self.update(ui.ctx());
        if self.error.is_none() && self.state.mode == Mode::Loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(text!("Подготовка медиафайла…"));
            });
            return;
        }
        let available_height = ui.available_height();
        // Short windows need one scroll area so the controls and every field can be reached.
        let scroll_preview = available_height < 200.0;
        let mut draw = |ui: &mut egui::Ui| {
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, file_error(error));
                self.show_metadata(ui, !scroll_preview);
                return;
            }
            self.controls(ui);
            self.show_metadata(ui, !scroll_preview);
            ui.separator();
            if let Some(texture) = &self.texture {
                let height = if scroll_preview {
                    available_height
                } else {
                    ui.available_height()
                };
                super::super::draw_image(ui, texture, height.max(1.0));
            } else if !scroll_preview
                && self.metadata.video.is_none()
                && let Some(audio) = self.metadata.audio
            {
                self.audio_disc(ui, audio);
            }
        };
        if scroll_preview {
            egui::ScrollArea::vertical()
                .id_salt("media-content")
                .min_scrolled_height(0.0)
                .auto_shrink([false, false])
                .show(ui, draw);
        } else {
            draw(ui);
        }
    }

    fn audio_disc(&self, ui: &mut egui::Ui, audio: super::AudioMetadata) {
        let p = Palette::from_ctx(ui.ctx());
        let size = ui.available_size();
        let radius = (size.y - 60.0).min(size.x - 30.0).min(250.0) * 0.5;
        if radius < 36.0 {
            return;
        }
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let center = rect.center() - egui::vec2(0.0, 16.0);
        let painter = ui.painter_at(rect);
        painter.circle_filled(center, radius, p.surface);
        for i in 0..10 {
            painter.circle_stroke(center, radius * (0.50 + i as f32 * 0.05), (1.0, p.raised));
        }
        painter.circle_filled(
            center,
            radius * 0.43,
            p.surface.lerp_to_gamma(p.mauve, 0.22),
        );
        icons::paint(
            ui,
            egui::Rect::from_center_size(center, egui::Vec2::splat(radius * 0.44)),
            Icon::Music,
            p.mauve,
        );
        if let Some(duration) = self.state.duration {
            let fraction = (self.state.position / duration).clamp(0.0, 1.0) as f32;
            let point =
                |t: f32| center + egui::Vec2::angled((t - 0.25) * std::f32::consts::TAU) * radius;
            if fraction > 0.0 {
                let arc = (0..=96)
                    .map(|i| point(fraction * i as f32 / 96.0))
                    .collect();
                painter.add(egui::Shape::line(arc, (3.0, p.mauve)));
            }
            painter.circle_filled(point(fraction), 4.0, p.mauve);
        }
        let info = [
            audio.codec.and_then(codec),
            audio
                .sample_rate
                .map(|rate| format!("{} {}", crate::i18n::display::decimal(rate, 0), text!("Гц"))),
            audio
                .channels
                .map(|count| format!("{} {count}", text!("Каналы"))),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("   ·   ");
        painter.text(
            center + egui::vec2(0.0, radius + 24.0),
            egui::Align2::CENTER_CENTER,
            info,
            egui::FontId::proportional(14.0),
            p.muted,
        );
    }

    fn show_metadata(&self, ui: &mut egui::Ui, scroll_rows: bool) {
        use metadata::field;

        metadata::section(ui, scroll_rows, |ui| {
            field(
                ui,
                crate::i18n::key!("Длительность"),
                self.state.duration.map(timestamp).as_deref(),
            );
            if let Some(video) = self.metadata.video {
                field(
                    ui,
                    crate::i18n::key!("Размер кадра"),
                    video.dimensions.map(metadata::dimensions).as_deref(),
                );
                field(
                    ui,
                    crate::i18n::key!("Видеокодек"),
                    video.codec.and_then(codec).as_deref(),
                );
                field(
                    ui,
                    crate::i18n::key!("Частота кадров"),
                    video
                        .fps
                        .map(|rate| {
                            format!(
                                "{} {}",
                                crate::i18n::display::decimal(rate, 2),
                                text!("кадр/с")
                            )
                        })
                        .as_deref(),
                );
            }
            if let Some(audio) = self.metadata.audio {
                field(
                    ui,
                    crate::i18n::key!("Аудиокодек"),
                    audio.codec.and_then(codec).as_deref(),
                );
                field(
                    ui,
                    crate::i18n::key!("Частота дискретизации"),
                    audio
                        .sample_rate
                        .map(|rate| {
                            format!("{} {}", crate::i18n::display::decimal(rate, 0), text!("Гц"))
                        })
                        .as_deref(),
                );
                field(
                    ui,
                    crate::i18n::key!("Каналы"),
                    audio.channels.map(|count| count.to_string()).as_deref(),
                );
            }
            if self.metadata.audio.is_none() && self.metadata.video.is_none() {
                field(ui, crate::i18n::key!("Медиадорожки"), None);
            }
        });
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        // Repeated clicks build on the last requested position, even before AVPlayer catches up.
        let mut seconds = self
            .dragging_to
            .or(self.seek.map(|(_, value)| value))
            .unwrap_or(self.state.position);
        ui.horizontal_wrapped(|ui| {
            let playing = self
                .button
                .map_or(self.state.playing(), |(_, intent)| intent);
            let label = if playing {
                text!("Пауза")
            } else {
                text!("Воспроизвести")
            };
            let play = ui.button(label);
            paint_focus(ui, &play, 5);
            if play.clicked() {
                let command = if playing {
                    Command::Pause
                } else {
                    Command::Play
                };
                self.button = self.send(command).map(|ticket| (ticket, !playing));
            }
            if let Some(duration) = self.state.duration {
                seconds = seconds.min(duration);
                for (delta, description) in [
                    (-10, text!("На 10 секунд назад")),
                    (10, text!("На 10 секунд вперёд")),
                ] {
                    let target = (seconds + f64::from(delta)).clamp(0.0, duration);
                    let caption =
                        crate::tr_format!("{seconds} s", seconds = format_args!("{delta:+}"));
                    let step = ui.add_enabled(
                        self.dragging_to.is_none() && target != seconds,
                        egui::Button::new(caption),
                    );
                    ui.ctx()
                        .accesskit_node_builder(step.id, |node| node.set_label(description));
                    paint_focus(ui, &step, 5);
                    if step.on_hover_text(description).clicked() {
                        seconds = target;
                        self.seek_to(seconds);
                    }
                }
            }
            if self.state.mode == Mode::Buffering {
                ui.spinner();
                ui.label(text!("Буферизация…"));
            }
        });
        if let Some(duration) = self.state.duration {
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 132.0).max(40.0);
                let response = ui.add(
                    egui::Slider::new(&mut seconds, 0.0..=duration)
                        .show_value(false)
                        .smart_aim(false),
                );
                ui.ctx()
                    .accesskit_node_builder(response.id, |node| node.set_label(text!("Позиция")));
                self.seek_widget = Some(response.id);
                if response.dragged() {
                    self.dragging_to = Some(seconds);
                }
                if response.drag_stopped() || (response.changed() && !response.dragged()) {
                    seconds = self.dragging_to.take().unwrap_or(seconds);
                    self.seek_to(seconds);
                }
                ui.label(format!("{} / {}", timestamp(seconds), timestamp(duration)));
            });
        } else {
            self.seek_widget = None;
            ui.label(crate::tr_format!(
                "{} / Duration unavailable",
                timestamp(seconds)
            ));
        }
    }

    fn seek_to(&mut self, seconds: f64) {
        self.seek = self
            .send(Command::Seek(seconds))
            .map(|ticket| (ticket, seconds));
    }

    fn send(&mut self, command: Command) -> Option<u64> {
        self.ticket = self.ticket.wrapping_add(1);
        if let Some(controller) = &self.controller
            && controller.commands.send((self.ticket, command)).is_ok()
        {
            return Some(self.ticket);
        }
        let worker_error = self
            .controller
            .as_ref()
            .and_then(|controller| controller.latest.lock().ok()?.error.take());
        self.error = Some(worker_error.unwrap_or_else(|| {
            MediaError::ControllerUnavailable
                .at(&self.target.location)
                .into()
        }));
        None
    }

    fn update(&mut self, ctx: &egui::Context) {
        let Some(controller) = &self.controller else {
            return;
        };
        let Ok(mut mailbox) = controller.latest.lock() else {
            self.error = Some(
                MediaError::ControllerUnavailable
                    .at(&self.target.location)
                    .into(),
            );
            return;
        };
        let update = std::mem::take(&mut *mailbox);
        drop(mailbox);
        if let Some(error) = update.error {
            self.error = Some(error);
            self.texture = None;
            return;
        }
        if let Some((ticket, state)) = update.state {
            self.state = state;
            if self
                .seek
                .is_some_and(|(pending, _)| ticket >= pending && !state.seeking)
            {
                self.seek = None;
            }
            if self.button.is_some_and(|(pending, _)| ticket >= pending) {
                self.button = None;
            }
        }
        if let Some(metadata) = update.metadata {
            self.metadata = metadata;
        }
        if let Some(Frame { size, rgba }) = update.frame {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                size.map(|dimension| dimension as usize),
                &rgba,
            );
            if let Some(texture) = &mut self.texture {
                texture.set(image, egui::TextureOptions::LINEAR);
            } else {
                self.texture =
                    Some(ctx.load_texture("media-preview", image, egui::TextureOptions::LINEAR));
            }
        }
    }
}

const STARTUP_LIMIT: Duration = Duration::from_secs(12);

#[derive(Default)]
struct Update {
    state: Option<(u64, State)>,
    frame: Option<Frame>,
    metadata: Option<Metadata>,
    error: Option<TransferError>,
}

struct Controller {
    commands: mpsc::Sender<(u64, Command)>,
    latest: Arc<Mutex<Update>>,
    cancel: Cancellation,
}

impl Controller {
    fn start(
        target: Target,
        cancel: Cancellation,
        ctx: &egui::Context,
    ) -> Result<Self, TransferError> {
        let (commands, incoming) = mpsc::channel();
        let latest = Arc::new(Mutex::new(Update::default()));
        let worker_latest = latest.clone();
        let worker_cancel = cancel.clone();
        let location = target.location.clone();
        let ctx = ctx.clone();
        let viewport = ctx.viewport_id();
        thread::Builder::new()
            .name("pawcommander-media".into())
            .spawn(move || {
                let repaint = || ctx.request_repaint_of(viewport);
                if let Err(error) =
                    run(&target, &incoming, &worker_latest, &worker_cancel, &repaint)
                    && !worker_cancel.is_requested()
                    && let Ok(mut update) = worker_latest.lock()
                {
                    update.error = Some(error);
                    drop(update);
                    repaint();
                }
            })
            .map_err(|source| {
                MediaError::Io {
                    action: MediaAction::StartController,
                    source,
                }
                .at(&location)
            })?;
        Ok(Self {
            commands,
            latest,
            cancel,
        })
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.cancel.request();
    }
}

fn run(
    target: &Target,
    incoming: &mpsc::Receiver<(u64, Command)>,
    latest: &Mutex<Update>,
    cancel: &Cancellation,
    repaint: &impl Fn(),
) -> Result<(), TransferError> {
    let mut session = Session::open(target, cancel)?;
    let began = Instant::now();
    let mut state = State::default();
    let mut applied = 0;
    while !cancel.is_requested() {
        let delay = if state.playing() || state.seeking || state.mode == Mode::Loading {
            32
        } else {
            120
        };
        let (ticket, command) = match incoming.recv_timeout(Duration::from_millis(delay)) {
            Ok(request) => request,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => (applied, Command::Poll),
        };
        let Snapshot {
            state: next,
            frame,
            metadata,
        } = session.update(command, cancel)?;
        if next.mode == Mode::Loading && began.elapsed() >= STARTUP_LIMIT {
            return Err(MediaError::LoadingTimedOut.at(&target.location).into());
        }
        if next != state || ticket != applied || frame.is_some() || metadata.is_some() {
            let Ok(mut update) = latest.lock() else {
                return Ok(());
            };
            update.state = Some((ticket, next));
            if frame.is_some() {
                update.frame = frame;
            }
            if metadata.is_some() {
                update.metadata = metadata;
            }
            drop(update);
            repaint();
        }
        applied = ticket;
        state = next;
    }
    Ok(())
}

fn codec(value: u32) -> Option<String> {
    let bytes = value.to_be_bytes();
    let name = match &bytes {
        b"avc1" | b"avc3" => "H.264",
        b"hvc1" | b"hev1" => "HEVC",
        b"mp4v" => "MPEG-4",
        b"aac " => "AAC",
        b"alac" => "ALAC",
        b"lpcm" | b"twos" | b"sowt" => "PCM",
        b".mp3" => "MP3",
        b"fLaC" => "FLAC",
        _ if bytes.iter().all(|byte| matches!(byte, b' '..=b'~')) => {
            let value = std::str::from_utf8(&bytes).ok()?.trim();
            return (!value.is_empty()).then(|| value.to_owned());
        }
        _ => return None,
    };
    Some(name.to_owned())
}

fn timestamp(seconds: f64) -> String {
    let total = seconds as u64;
    let hours = total / 3600;
    let minutes = (total / 60) % 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::media::{AudioMetadata, VideoMetadata};
    use crate::test_ui::ContextExt as _;
    use crate::vfs::Location;

    fn visible(frame: &egui::FullOutput, name: &str) -> Option<egui::Pos2> {
        frame
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(label) if label.galley.job.text == name => {
                    let center = label.pos + label.galley.size() * 0.5;
                    clipped.clip_rect.contains(center).then_some(center)
                }
                _ => None,
            })
    }

    fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    }

    #[test]
    fn skip_buttons_accumulate_pending_seeks_and_stop_at_both_ends() {
        let ctx = egui::Context::default();
        let (commands, requested) = mpsc::channel();
        let mut player = Player::new(Location::Local("fixture.wav".into()).into());
        player.controller = Some(Controller {
            commands,
            latest: Arc::new(Mutex::new(Update::default())),
            cancel: Cancellation::default(),
        });
        player.state.mode = Mode::Paused;
        let draw = |player: &mut Player, events| {
            ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(310.0, 100.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| player.controls(ui),
            )
        };
        let back = crate::tr_format!("{seconds} s", seconds = "-10");
        let forward = crate::tr_format!("{seconds} s", seconds = "+10");
        let unknown = draw(&mut player, vec![]);
        assert!(visible(&unknown, &back).is_none());
        assert!(visible(&unknown, &forward).is_none());
        player.state.duration = Some(12.5);
        for (caption, target) in [
            (&back, None),
            (&forward, Some(10.0)),
            (&forward, Some(12.5)),
            (&forward, None),
            (&back, Some(2.5)),
            (&back, Some(0.0)),
            (&back, None),
        ] {
            let pos = visible(&draw(&mut player, vec![]), caption).unwrap();
            draw(&mut player, click(pos));
            if let Some(target) = target {
                let (ticket, Command::Seek(seconds)) = requested.try_recv().unwrap() else {
                    panic!("expected a seek without changing playback");
                };
                assert_eq!(seconds, target);
                assert_eq!(player.seek, Some((ticket, target)));
            }
            assert!(requested.try_recv().is_err());
        }
    }

    #[test]
    fn short_media_preview_scrolls_to_channels_and_back_to_play() {
        let ctx = egui::Context::default();
        let cancel = Cancellation::default();
        let (commands, _requested) = mpsc::channel();
        let mut player = Player::new(Location::Local("fixture.mp4".into()).into());
        player.controller = Some(Controller {
            commands,
            latest: Arc::new(Mutex::new(Update::default())),
            cancel: cancel.clone(),
        });
        player.state = State {
            mode: Mode::Paused,
            duration: Some(12.0),
            ..State::default()
        };
        player.metadata = Metadata {
            video: Some(VideoMetadata {
                dimensions: Some([352, 208]),
                codec: Some(u32::from_be_bytes(*b"avc1")),
                fps: Some(24.0),
            }),
            audio: Some(AudioMetadata {
                codec: Some(u32::from_be_bytes(*b"aac ")),
                sample_rate: Some(44100.0),
                channels: Some(1),
            }),
        };
        let draw = |player: &mut Player, events| {
            ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(360.0, 240.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().animation_time = 0.0;
                    ui.add_space(142.0);
                    player.show(ui, &cancel);
                },
            )
        };
        draw(&mut player, vec![]);
        let header = visible(&draw(&mut player, vec![]), text!("Метаданные")).unwrap();
        draw(&mut player, click(header));
        let scroll = |player: &mut Player, delta| {
            draw(
                player,
                vec![
                    egui::Event::PointerMoved(egui::pos2(100.0, 232.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, delta),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            for _ in 0..12 {
                draw(player, vec![]);
            }
            draw(player, vec![])
        };
        let bottom = scroll(&mut player, -700.0);
        assert!(visible(&bottom, text!("Каналы")).is_some());
        let top = scroll(&mut player, 700.0);
        assert!(visible(&top, text!("Воспроизвести")).is_some());
    }

    #[test]
    fn keyboard_seek_holds_the_requested_position_until_the_worker_finishes() {
        let ctx = egui::Context::default();
        let cancel = Cancellation::default();
        let latest = Arc::new(Mutex::new(Update::default()));
        let (commands, requested) = mpsc::channel();
        let mut player = Player::new(Location::Local("fixture.mp4".into()).into());
        player.controller = Some(Controller {
            commands,
            latest: latest.clone(),
            cancel: cancel.clone(),
        });
        let paused = State {
            mode: Mode::Paused,
            position: 2.0,
            duration: Some(12.0),
            seeking: false,
        };
        latest.lock().unwrap().state = Some((0, paused));
        let draw = |player: &mut Player, events| {
            ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(730.0, 480.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| player.show(ui, &cancel),
            );
        };
        draw(&mut player, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(player.seek_widget.unwrap()));
        draw(&mut player, vec![]);
        assert!(player.seek_focused(&ctx));
        draw(
            &mut player,
            vec![egui::Event::Key {
                key: egui::Key::ArrowRight,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let (ticket, Command::Seek(position)) = requested.try_recv().unwrap() else {
            panic!("expected a seek from the focused time slider");
        };
        assert!(position > paused.position);

        for (acknowledged, state) in [
            (0, paused),
            (
                ticket,
                State {
                    seeking: true,
                    ..paused
                },
            ),
        ] {
            latest.lock().unwrap().state = Some((acknowledged, state));
            draw(&mut player, vec![]);
            assert_eq!(player.seek, Some((ticket, position)));
        }
        latest.lock().unwrap().state = Some((ticket, State { position, ..paused }));
        draw(&mut player, vec![]);
        assert_eq!(player.seek, None);
        assert_eq!(player.state.position, position);
        assert!(requested.try_recv().is_err());

        assert!(!cancel.is_requested());
        drop(player);
        assert!(cancel.is_requested());
    }
}
