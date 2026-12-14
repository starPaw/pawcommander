use super::{
    show_progress_with_stop, Catalog, CollectionsDialog, ComparisonBody, ComparisonDialog,
    Location, PawCommander, Phase,
};
use crate::{
    i18n::{
        display::{launch_location, macos_path},
        file_error, key, text,
    },
    name_match::normalize,
    vfs::collections::{
        finder_tags::{self, Plan, Snapshot, Tag},
        Member,
    },
};
use eframe::egui;
use std::{path::PathBuf, sync::Arc};

struct Link {
    group: usize,
    row: usize,
    member: Member,
}

impl Link {
    fn current(&self, catalog: &Catalog) -> bool {
        catalog
            .collections
            .get(self.group)
            .and_then(|group| group.members.get(self.row))
            .is_some_and(|member| finder_tags::same_member(&self.member, member))
    }
}

enum Output {
    Read(Arc<Snapshot>),
    Names(Vec<String>),
}

pub(super) enum Response {
    Open,
    Back,
    Imported(String),
    Apply(Box<Plan>),
}

pub(super) struct Editor {
    path: PathBuf,
    link: Option<Link>,
    phase: Phase<Output>,
    draft: Option<Draft>,
    notice: Option<String>,
}

struct Draft {
    snapshot: Arc<Snapshot>,
    tags: Vec<Tag>,
    editing: Option<usize>,
    name: String,
    color: u8,
    importing: Vec<String>,
}

impl Editor {
    pub(super) fn selection(path: PathBuf, ctx: &egui::Context) -> Self {
        Self::new(path, None, ctx)
    }

    pub(super) fn member(group: usize, row: usize, member: Member, ctx: &egui::Context) -> Self {
        Self::new(
            member.last_path().unwrap_or_default(),
            Some(Link { group, row, member }),
            ctx,
        )
    }

    fn new(path: PathBuf, link: Option<Link>, ctx: &egui::Context) -> Self {
        let selected = path.clone();
        let member = link.as_ref().map(|item| item.member.clone());
        Self {
            path,
            link,
            phase: Phase::start(ctx, move |progress| {
                Snapshot::read(selected, member.as_ref(), progress)
                    .map(|value| Output::Read(Arc::new(value)))
            }),
            draft: None,
            notice: None,
        }
    }

    pub(super) fn poll(&mut self) {
        self.phase.poll();
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, catalog: &mut Catalog) -> Response {
        if matches!(self.phase, Phase::Finished(_)) {
            match std::mem::replace(&mut self.phase, Phase::Ready) {
                Phase::Finished(Output::Read(snapshot)) => {
                    self.draft = Some(Draft {
                        tags: snapshot.tags.clone(),
                        snapshot,
                        editing: None,
                        name: String::new(),
                        color: 0,
                        importing: Vec::new(),
                    });
                }
                Phase::Finished(Output::Names(names)) => {
                    if let Some(link) = &self.link
                        && link.current(catalog)
                    {
                        let value = names.join(", ");
                        catalog.collections[link.group].members[link.row].tags = names;
                        return Response::Imported(value);
                    }
                    self.notice = Some(
                        text!("Участник коллекции изменился. Откройте редактор заново.").into(),
                    );
                }
                _ => unreachable!(),
            }
        }
        let modal=egui::Modal::new(egui::Id::unique("finder-tags")).show(ctx,|ui|{
            ui.set_width((ctx.content_rect().width()-48.).clamp(280.,730.));
            ui.heading(text!("Теги Finder"));
            let path=macos_path(&self.path);
            ui.add(egui::Label::new(&path).selectable(true).truncate()).on_hover_text(path);
            let mut action=Response::Open;
            egui::ScrollArea::vertical().id_salt("finder-tag-body")
                .max_height((ctx.content_rect().height()-170.).max(106.)).show(ui,|ui|{
                match &mut self.phase{
                    Phase::Running(worker)=>show_progress_with_stop(ui,worker,key!("Проверяем теги Finder…"),key!("Остановка…")),
                    Phase::Stopped=>{ui.label(text!("Операция остановлена"));}
                    Phase::Failed(error)=>{ui.colored_label(ui.visuals().error_fg_color,error.message(text!("Теги Finder")));}
                    Phase::Ready=>{
                        if let Some(message)=&self.notice{ui.colored_label(ui.visuals().error_fg_color,message);}
                        if let Some(draft)=&mut self.draft{
                            let selected=!draft.importing.is_empty();
                            ui.add_enabled_ui(!selected,|ui|draft.edit(ui,&mut self.notice));
                            if let Some(link)=&self.link{
                                if !link.current(catalog){
                                    ui.colored_label(ui.visuals().error_fg_color,text!("Участник коллекции изменился. Откройте редактор заново."));
                                    return;
                                }
                                if draft.exchange(ui,link,&catalog.collections[link.group].name,&mut self.notice){
                                    let selected=draft.importing.clone();
                                    let snapshot=Arc::clone(&draft.snapshot);
                                    let current=link.member.tags.clone();
                                    self.phase=Phase::start(ctx,move|progress|{
                                        let names=finder_tags::merge_names(&current,&selected)?;
                                        snapshot.verify(progress)?;
                                        Ok(Output::Names(names))
                                    });
                                    return;
                                }
                            }
                            if draft.review(ui){
                                action=Response::Apply(Box::new(Plan{snapshot:Arc::clone(&draft.snapshot),tags:draft.tags.clone()}));
                            }
                        }
                    }
                    Phase::Finished(_)=>(),
                }
            });
            ui.separator();
            if let Phase::Running(worker)=&self.phase{
                if ui.button(text!("Остановить")).clicked(){worker.progress.cancel.request();}
            }else if ui.button(text!("Отмена")).clicked(){
                return Response::Back;
            }
            action
        });
        if modal.should_close() {
            if let Phase::Running(worker) = &self.phase {
                worker.progress.cancel.request();
            } else {
                return Response::Back;
            }
        }
        modal.inner
    }
}

fn color(value: u8) -> (&'static str, egui::Color32) {
    let (label, rgb) = match value {
        1 => (text!("Серый"), [145, 145, 151]),
        2 => (text!("Зелёный"), [44, 184, 78]),
        3 => (text!("Фиолетовый"), [173, 86, 217]),
        4 => (text!("Синий"), [17, 134, 239]),
        5 => (text!("Жёлтый"), [240, 194, 44]),
        6 => (text!("Красный"), [244, 76, 68]),
        7 => (text!("Оранжевый"), [248, 145, 27]),
        _ => (text!("Без цвета"), [144, 144, 144]),
    };
    (label, egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
}

fn swatch(ui: &mut egui::Ui, index: u8) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12., 16.), egui::Sense::hover());
    if index == 0 {
        ui.painter()
            .circle_stroke(rect.center(), 5., (1., ui.visuals().text_color()));
    } else {
        ui.painter()
            .circle_filled(rect.center(), 5., color(index).1);
    }
}

fn describe(tag: &Tag) -> String {
    format!("{} · {}", tag.name.escape_debug(), color(tag.color).0)
}

impl Draft {
    fn adding(&self) -> bool {
        self.editing.is_some() || !self.name.is_empty()
    }

    fn clear(&mut self) {
        self.name.clear();
        self.editing = None;
        self.color = 0;
    }

    fn edit(&mut self, ui: &mut egui::Ui, notice: &mut Option<String>) {
        ui.separator();
        ui.label(text!(
            "Выберите тег для правки. Изменения попадут в Finder только после применения."
        ));
        if self.tags.is_empty() {
            ui.weak(text!("У объекта нет тегов Finder."));
        }
        egui::ScrollArea::vertical()
            .id_salt("finder-draft-tags")
            .max_height(105.)
            .show(ui, |ui| {
                for (index, tag) in self.tags.iter().enumerate() {
                    ui.horizontal(|ui| {
                        swatch(ui, tag.color);
                        let label = describe(tag);
                        if ui
                            .add(
                                egui::Button::selectable(self.editing == Some(index), &label)
                                    .truncate(),
                            )
                            .on_hover_text(label)
                            .clicked()
                        {
                            self.editing = Some(index);
                            self.name.clone_from(&tag.name);
                            self.color = tag.color;
                            *notice = None;
                        }
                    });
                }
            });
        ui.horizontal_wrapped(|ui| {
            let label = text!("Название тега Finder");
            ui.add(
                egui::TextEdit::singleline(&mut self.name)
                    .hint_text(label)
                    .desired_width(220.)
                    .char_limit(255),
            )
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::TextInput, ui.is_enabled(), label)
            });
            if ui
                .button(if self.editing.is_some() {
                    text!("Обновить тег")
                } else {
                    text!("Добавить тег")
                })
                .clicked()
            {
                match finder_tags::edit(&mut self.tags, self.editing, &self.name, self.color) {
                    Ok(()) => {
                        self.clear();
                        *notice = None;
                    }
                    Err(error) => *notice = Some(file_error(&error)),
                }
            }
            if let Some(index) = self.editing
                && ui.button(text!("Убрать тег")).clicked()
            {
                self.tags.remove(index);
                self.clear();
                *notice = None;
            }
            if self.adding() && ui.button(text!("Сбросить поле")).clicked() {
                self.clear();
                *notice = None;
            }
        });
        ui.horizontal_wrapped(|ui| {
            for index in 0..=7 {
                swatch(ui, index);
                ui.selectable_value(&mut self.color, index, color(index).0);
            }
        });
    }

    fn exchange(
        &mut self,
        ui: &mut egui::Ui,
        link: &Link,
        group: &str,
        notice: &mut Option<String>,
    ) -> bool {
        ui.separator();
        ui.strong(format!(
            "{} · {}",
            text!("Теги коллекции"),
            group.escape_debug()
        ));
        ui.label(text!(
            "Коллекция хранит имена. Совпадающие теги и их цвета остаются без изменений."
        ));
        if !link.member.tags.is_empty() {
            ui.label(text!(
                "Нажмите имя, чтобы добавить его в Finder с выбранным цветом."
            ));
            ui.horizontal_wrapped(|ui| {
                for tag in &link.member.tags {
                    let enabled = !self.adding()
                        && self.importing.is_empty()
                        && !finder_tags::contains(&self.tags, tag);
                    if ui.add_enabled(enabled, egui::Button::new(tag)).clicked() {
                        *notice = finder_tags::edit(&mut self.tags, None, tag, self.color)
                            .err()
                            .map(|error| file_error(&error));
                    }
                }
            });
        }
        if self.tags != self.snapshot.tags || self.adding() {
            return false;
        }
        let candidates = self
            .snapshot
            .tags
            .iter()
            .filter(|tag| {
                !link
                    .member
                    .tags
                    .iter()
                    .any(|name| normalize(name) == normalize(&tag.name))
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return false;
        }
        ui.label(text!("Выберите имена Finder для добавления в коллекцию."));
        egui::ScrollArea::vertical().max_height(112.).id_salt("finder-import").show(ui,|ui|{
            for tag in candidates{
                let mut selected=self.importing.contains(&tag.name);
                let label=format!("{} · {}",text!("В коллекцию"),describe(tag));
                let allowed=finder_tags::merge_names(&link.member.tags,std::slice::from_ref(&tag.name)).is_ok();
                if ui.add_enabled(allowed,egui::Checkbox::new(&mut selected,label))
                    .on_disabled_hover_text(text!("В коллекции до 16 тегов. Имя до 48 знаков без запятых и пробелов по краям.")).changed(){
                    if selected {self.importing.push(tag.name.clone());}
                    else {self.importing.retain(|name|name!=&tag.name);}
                    *notice=None;
                }
            }
        });
        ui.add_enabled(
            !self.importing.is_empty(),
            egui::Button::new(text!("Скопировать имена в коллекцию")),
        )
        .clicked()
    }

    fn review(&mut self, ui: &mut egui::Ui) -> bool {
        if self.tags == self.snapshot.tags {
            return false;
        }
        ui.separator();
        let list = |tags: &[Tag]| {
            if tags.is_empty() {
                text!("Нет тегов").to_owned()
            } else {
                tags.iter()
                    .map(describe)
                    .collect::<Vec<_>>()
                    .join("   /   ")
            }
        };
        ui.label(format!(
            "{} · {}",
            text!("До изменения"),
            list(&self.snapshot.tags)
        ));
        ui.strong(format!(
            "{} · {}",
            text!("После изменения"),
            list(&self.tags)
        ));
        if self.adding() {
            ui.label(text!("Завершите правку тега или сбросьте поле."));
        }
        ui.add_enabled(
            !self.adding(),
            egui::Button::new(text!("Применить теги Finder")),
        )
        .clicked()
    }
}

impl PawCommander {
    pub(in crate::app) fn open_finder_tags(&mut self, path: Location, ctx: &egui::Context) {
        let Location::Local(local) = path else {
            return;
        };
        if self.comparison.is_some() || self.conflict_open() {
            return;
        }
        let mut dialog = CollectionsDialog::new(None, Vec::new());
        dialog.direct_finder = true;
        dialog.finder = Some(Box::new(Editor::selection(local, ctx)));
        self.comparison = Some(ComparisonDialog::new(
            ComparisonBody::Collections(Box::new(dialog)),
            None,
            ctx,
        ));
    }

    pub(in crate::app) fn apply_finder_tags(&mut self, plan: Plan, ctx: &egui::Context) {
        let label = text!("Изменить теги Finder");
        let target = Location::Local(plan.snapshot.path.clone());
        let description = format!("{label} · {}", launch_location(&target));
        self.start_typed_stoppable_job(ctx, label, description, move |progress| {
            plan.apply(progress)?;
            Ok(text!("Теги Finder обновлены.").into())
        });
    }
}
