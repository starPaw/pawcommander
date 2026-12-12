use super::{Library, Pending, Projects, Template};
use crate::{
    i18n::text,
    vfs::project_templates::{MAX_NODES, MAX_TEXT},
};
use eframe::egui;

fn field(
    ui: &mut egui::Ui,
    title: &str,
    value: &mut String,
    width: f32,
    limit: usize,
    focus: bool,
) -> egui::Response {
    let label = ui.label(title);
    let response = ui
        .add(
            egui::TextEdit::singleline(value)
                .desired_width(width)
                .char_limit(limit),
        )
        .labelled_by(label.id);
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(title));
    if focus && !ui.is_sizing_pass() {
        response.request_focus();
    }
    response
}

impl Projects {
    pub(super) fn edit(&mut self, ui: &mut egui::Ui, library: &mut Library) {
        let w = (ui.available_width() * 0.32).max(100.);
        ui.horizontal_wrapped(|ui| {
            let change = field(
                ui,
                text!("Имя проекта"),
                &mut self.project,
                w,
                256,
                self.focus_project,
            );
            if !ui.is_sizing_pass() {
                self.focus_project = false;
            }
            if change.changed() {
                self.notice = None;
            }
            ui.label(format!("{{date}} = {}", self.date));
        });
        ui.small(text!("Используйте {name} и {date} в именах и тексте. Двойные фигурные скобки сохраняют переменную как текст."));
        let mut load = None;
        ui.horizontal_wrapped(|ui| {
            if field(
                ui,
                text!("Название шаблона"),
                &mut self.draft.title,
                w,
                81,
                false,
            )
            .changed()
            {
                self.edited();
            }
            egui::ComboBox::from_id_salt("project-template-library")
                .selected_text(text!("Открыть шаблон"))
                .show_ui(ui, |ui| {
                    if ui.button(text!("Начальный шаблон")).clicked() {
                        load = Some(None);
                        ui.close();
                    }
                    for (i, saved) in library.entries().iter().enumerate() {
                        if ui.button(&saved.title).clicked() {
                            load = Some(Some(i));
                            ui.close();
                        }
                    }
                });
            if ui
                .add_enabled(
                    !library.damaged(),
                    egui::Button::new(text!("Сохранить шаблон")),
                )
                .clicked()
            {
                self.store(library, false);
            }
            if let Some(index) = library.find(&self.draft.title)
                && ui.button(text!("Удалить шаблон")).clicked()
            {
                self.pending = Some(Pending::RemoveTemplate(index));
            }
        });
        if let Some(target) = load {
            if self.dirty {
                self.pending = Some(Pending::Load(target));
            } else {
                self.reset(target.map(|index| &library.entries()[index]));
            }
        }
        if library.damaged() {
            ui.colored_label(ui.visuals().error_fg_color,text!("Библиотека шаблонов повреждена. Сохранение отключено, исходные данные сохранены."));
        } else {
            ui.small(text!("Шаблоны сохраняются в локальном профиле открытым текстом. Не включайте пароли и ключи."));
        }
        ui.separator();
        let height = (ui.ctx().content_rect().height() - 372.).clamp(128., 351.);
        ui.columns(2,|columns|{
            tree(&mut columns[0],&self.draft,&mut self.selected,height);
            let ui=&mut columns[1];
            let entry=&mut self.draft.nodes[self.selected];
            let title=if self.selected==0{text!("Шаблон имени корневой папки")}else{text!("Имя элемента")};
            ui.label(title);
            let field=ui.add(egui::TextEdit::singleline(&mut entry.name).id_salt(("component",self.selected)).desired_width(f32::INFINITY).char_limit(256));
            ui.ctx().accesskit_node_builder(field.id,|node|node.set_label(title));
            if self.focus_component && !ui.is_sizing_pass(){
                field.request_focus();
                self.focus_component=false;
            }
            let mut changed=field.changed();
            if let Some(body)=&mut entry.body{
                ui.label(text!("Текст файла в UTF-8"));
                let field=egui::ScrollArea::vertical().id_salt(("project-text",self.selected)).max_height((height-78.).max(60.)).show(ui,|ui|{
                    ui.add(egui::TextEdit::multiline(body).id_salt(("content",self.selected))
                        .desired_rows(6).desired_width(f32::INFINITY).char_limit(MAX_TEXT+1).code_editor())
                }).inner;
                ui.ctx().accesskit_node_builder(field.id,|node|node.set_label(text!("Текст файла в UTF-8")));
                changed|=field.changed();
            }else{
                ui.small(text!("Новые элементы добавляются в выбранную папку. Для файла используется его родительская папка."));
            }
            if changed {self.edited();}
        });
        ui.horizontal_wrapped(|ui| {
            for (file, label) in [
                (false, text!("Добавить папку")),
                (true, text!("Добавить текстовый файл")),
            ] {
                if ui
                    .add_enabled(self.draft.nodes.len() < MAX_NODES, egui::Button::new(label))
                    .clicked()
                    && let Some(index) = self.draft.append(self.selected, file)
                {
                    self.selected = index;
                    self.focus_component = true;
                    self.edited();
                }
            }
            if ui
                .add_enabled(
                    self.selected != 0,
                    egui::Button::new(text!("Убрать из дерева")),
                )
                .clicked()
            {
                self.pending = Some(Pending::RemoveNode);
            }
        });
    }

    fn edited(&mut self) {
        self.dirty = true;
        self.notice = None;
    }
}

fn tree(ui: &mut egui::Ui, draft: &Template, selected: &mut usize, height: f32) {
    egui::ScrollArea::vertical()
        .id_salt("project-tree")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (index, depth) in draft.order() {
                let item = &draft.nodes[index];
                let kind = if item.body.is_some() {
                    text!("Файл")
                } else {
                    text!("Папка")
                };
                let name = if item.name.is_empty() {
                    text!("Без имени")
                } else {
                    &item.name
                };
                let caption = format!("{kind} · {name}");
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(depth as f32 * 10.);
                        let row = ui
                            .add(egui::Button::selectable(index == *selected, &caption).truncate());
                        if row.clicked() {
                            *selected = index;
                        }
                        row.on_hover_text(&caption);
                    })
                });
            }
        });
}

pub(super) fn review(ui: &mut egui::Ui, tree_data: &Template, selected: &mut usize, height: f32) {
    ui.columns(2, |columns| {
        tree(&mut columns[0], tree_data, selected, height);
        let ui = &mut columns[1];
        let node = &tree_data.nodes[*selected];
        ui.add(egui::Label::new(egui::RichText::new(&node.name).strong()).truncate())
            .on_hover_text(&node.name);
        if let Some(body) = &node.body {
            egui::ScrollArea::both()
                .id_salt(("project-preview", *selected))
                .max_height((height - 35.).max(58.))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(body).monospace())
                            .selectable(true)
                            .extend(),
                    );
                });
        } else {
            ui.weak(text!("Выберите файл для просмотра текста."));
        }
    });
}
