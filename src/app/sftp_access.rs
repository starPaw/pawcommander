//! Access and environment labels share a menu, never a setting or identity.
use super::{actions::Action, PawCommander};
use crate::{
    i18n::text,
    vfs::{
        sftp_access::{Access, Account},
        Endpoint, Location,
    },
};
use eframe::egui;

const KEY: &str = "pawcommander.sftp_access.v1";

pub(super) fn load(storage: Option<&dyn eframe::Storage>) -> Access {
    Access::load(
        storage
            .and_then(|storage| storage.get_string(KEY))
            .as_deref(),
    )
}

pub(super) fn save(storage: &mut dyn eframe::Storage, access: &Access) {
    if let Some(value) = access.saved() {
        storage.set_string(KEY, value);
    }
}

pub(super) fn status(read_only: bool) -> &'static str {
    if read_only {
        text!("SFTP · Только чтение")
    } else {
        text!("PawCommander не ограничивает запись")
    }
}

pub(super) fn badge(ui: &mut egui::Ui, compact: bool) {
    let full = status(true);
    let label = if compact {
        "RO"
    } else {
        text!("Только чтение")
    };
    let color = crate::theme::Palette::from_ctx(ui.ctx()).yellow;
    let response = ui.add(
        egui::Label::new(egui::RichText::new(label).strong().color(color).size(11.0)).extend(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), full));
    response.on_hover_text(full);
}

pub(super) fn menu(
    ui: &mut egui::Ui,
    account: &Endpoint,
    access: &Access,
    actions: &mut Vec<Action>,
) {
    let locked = access.restricted(account);
    ui.separator();
    ui.strong(status(locked));
    ui.add(egui::Label::new(text!("Доступ задаётся для пользователя, хоста и порта независимо от метки, ключа и ProxyJump.")).wrap());
    ui.add(egui::Label::new(text!("Защита действует в PawCommander. Другие программы и открытые SSH-сеансы сохраняют свои права.")).wrap());
    if access.damaged() {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            text!("Настройка повреждена. По умолчанию запись запрещена для всех подключений."),
        );
    }
    if locked {
        ui.menu_button(text!("Разрешить запись…"), |ui| {
            ui.set_max_width(260.0);
            let account = Account::from(account);
            ui.strong(account.label());
            ui.add(
                egui::Label::new(text!("Файлы на сервере можно будет изменять и удалять.")).wrap(),
            );
            if ui
                .button(text!("Разрешить запись для этой учётной записи"))
                .clicked()
            {
                actions.push(Action::SetSftpReadOnly(account, false));
                ui.close();
            }
        });
    } else if ui.button(text!("Включить только чтение")).clicked() {
        actions.push(Action::SetSftpReadOnly(Account::from(account), true));
        ui.close();
    }
}

impl PawCommander {
    pub(super) fn change_sftp_access(
        &mut self,
        account: Account,
        read_only: bool,
        ctx: &egui::Context,
    ) {
        // Never change a policy mid-publication/rollback, or silently grant an
        // already waiting operation more rights than it had at submission.
        if self.application_job.is_some()
            || self.jobs.current.is_some()
            || (!read_only && self.jobs.is_busy())
        {
            self.notice = Some((
                text!("Дождитесь завершения операций перед изменением доступа SFTP.").into(),
                true,
            ));
            return;
        }
        let label = account.label();
        self.settings.sftp_access.set(account, read_only);
        self.notice = Some((format!("{} · {label}", status(read_only)), false));
        ctx.request_repaint();
    }

    pub(super) fn block_sftp_launch(&mut self, path: &Location) -> bool {
        if !self.settings.sftp_access.blocks(path) {
            return false;
        }
        self.notice = Some((format!("{} · {}", status(true), text!("Запуск редактора или терминала для этого подключения заблокирован. Скачайте копию для локальной работы.")), true));
        true
    }
}
