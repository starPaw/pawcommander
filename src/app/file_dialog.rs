use crate::{i18n::text, macos_file_url};
use eframe::egui;
use objc2::{rc::Retained, MainThreadMarker};
use objc2_app_kit::{
    NSModalResponse, NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSSavePanel,
};
use objc2_foundation::NSString;
use std::{path::PathBuf, sync::mpsc};

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Open,
    Save {
        suggested_name: &'static str,
        message: &'static str,
    },
}

pub(super) struct Picker {
    panel: Retained<NSSavePanel>,
    result: mpsc::Receiver<NSModalResponse>,
    pub(super) mode: Mode,
}

impl Picker {
    pub(super) fn folder(ctx: &egui::Context) -> Result<Self, String> {
        Self::configured(Mode::Open, Some(true), ctx)
    }

    pub(super) fn open(mode: Mode, ctx: &egui::Context) -> Result<Self, String> {
        Self::configured(mode, None, ctx)
    }

    pub(super) fn time_machine(folder: bool, ctx: &egui::Context) -> Result<Self, String> {
        Self::configured(Mode::Open, Some(folder), ctx)
    }

    fn configured(
        mode: Mode,
        backup_folder: Option<bool>,
        ctx: &egui::Context,
    ) -> Result<Self, String> {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| text!("Не удалось открыть окно выбора файла."))?;
        let panel = match mode {
            Mode::Open => {
                let panel = NSOpenPanel::openPanel(mtm);
                if let Some(folder) = backup_folder {
                    panel.setAllowsMultipleSelection(false);
                    panel.setCanChooseDirectories(folder);
                    panel.setCanChooseFiles(!folder);
                    panel.setResolvesAliases(false);
                    panel.setShowsHiddenFiles(!folder);
                }
                Retained::into_super(panel)
            }
            Mode::Save {
                suggested_name,
                message,
            } => {
                let panel = NSSavePanel::savePanel(mtm);
                panel.setNameFieldStringValue(&NSString::from_str(suggested_name));
                panel.setMessage(Some(&NSString::from_str(message)));
                panel
            }
        };
        let (send, result) = mpsc::channel();
        let ctx = ctx.clone();
        let completion = block2::RcBlock::new(move |response| {
            let _ = send.send(response);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        });
        panel.beginWithCompletionHandler(&completion);
        Ok(Self {
            panel,
            result,
            mode,
        })
    }

    pub(super) fn poll(&self) -> Option<Result<Option<PathBuf>, String>> {
        match self.result.try_recv() {
            Ok(response) if response == NSModalResponseOK => {
                let path = self
                    .panel
                    .URL()
                    .and_then(|url| macos_file_url::to_path(&url));
                Some(
                    path.map(Some)
                        .ok_or_else(|| text!("Путь к выбранному файлу недоступен.").into()),
                )
            }
            Ok(response) if response == NSModalResponseCancel => Some(Ok(None)),
            Err(mpsc::TryRecvError::Empty) => None,
            Ok(_) | Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(text!("Не удалось открыть окно выбора файла.").into()))
            }
        }
    }
}
