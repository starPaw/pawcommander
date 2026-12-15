//! AppKit owns the menu while the item is visible. Menu targets only enqueue
//! typed, non-mutating navigation requests. There is no borrowed app pointer.
use super::{Intent, Model, Row};
use crate::i18n::text;
use eframe::egui;
use objc2::{
    define_class, msg_send, rc::Retained, runtime::AnyObject, sel, DefinedClass, MainThreadOnly,
};
use objc2_app_kit::{NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSObject, NSString};
use std::{cell::Cell, ffi::c_void, ptr::NonNull, rc::Rc};

unsafe extern "C" {
    fn paw_menu_bar_install() -> *mut c_void;
    fn paw_menu_bar_tracking(token: *mut c_void) -> bool;
    fn paw_menu_bar_update(token: *mut c_void, menu: *const NSMenu, count: usize) -> bool;
    fn paw_menu_bar_remove(token: *mut c_void);
    fn paw_menu_bar_activate();
}

type Event = Rc<Cell<Option<Intent>>>;
struct State {
    ctx: egui::Context,
    action: Intent,
    event: Event,
}

define_class!(
    // SAFETY: NSObject has no subclass requirements. Only main-thread menu
    // items bind to this selector and their target lives with the menu.
    #[unsafe(super(NSObject))]
    #[thread_kind=MainThreadOnly]
    #[name="PawCommanderStatusAction"]
    #[ivars=State]
    struct Target;
    impl Target{
        #[unsafe(method(pawChooseMenuItem:))]
        fn choose(&self,_sender:&AnyObject){
            let state=self.ivars();
            state.event.set(Some(state.action.clone()));
            if !matches!(state.action,Intent::Hide){
                // SAFETY: this is an AppKit action on the main thread.
                unsafe{paw_menu_bar_activate()};
                for command in [egui::ViewportCommand::Visible(true),egui::ViewportCommand::Minimized(false),egui::ViewportCommand::Focus]{
                    state.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT,command);
                }
            }
            state.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
);

pub(super) struct Native {
    mtm: MainThreadMarker,
    item: NonNull<c_void>,
    event: Event,
    model: Option<Model>,
    // NSMenuItem.target is weak. Keep targets alive until after detach.
    targets: Vec<Retained<Target>>,
}

impl Native {
    pub(super) fn install() -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        // SAFETY: mtm proves this is AppKit's main thread. The item is
        // returned at +1 and released exactly once in Drop.
        let item = NonNull::new(unsafe { paw_menu_bar_install() })?;
        Some(Self {
            mtm,
            item,
            event: Rc::new(Cell::new(None)),
            model: None,
            targets: Vec::new(),
        })
    }
    pub(super) fn take(&self) -> Option<Intent> {
        self.event.take()
    }
    pub(super) fn tracking(&self) -> bool {
        // SAFETY: self owns the live token and can only run on the main thread.
        unsafe { paw_menu_bar_tracking(self.item.as_ptr()) }
    }

    pub(super) fn update(&mut self, ctx: &egui::Context, model: Model) {
        if self.model.as_ref() == Some(&model) {
            return;
        }
        let mtm = self.mtm;
        let mut targets = Vec::new();
        let add = |menu: &NSMenu, row: &Row, targets: &mut Vec<Retained<Target>>| {
            let item = NSMenuItem::new(mtm);
            item.setTitle(&NSString::from_str(&row.title));
            if let Some(action) = &row.intent {
                item.setEnabled(true);
                let target = Target::alloc(mtm).set_ivars(State {
                    ctx: ctx.clone(),
                    action: action.clone(),
                    event: self.event.clone(),
                });
                // SAFETY: NSObject.init is the designated initializer. The
                // selector and target have the AppKit action signature.
                unsafe {
                    let target: Retained<Target> = msg_send![super(target), init];
                    item.setTarget(Some(&target));
                    item.setAction(Some(sel!(pawChooseMenuItem:)));
                    targets.push(target);
                }
            } else {
                item.setEnabled(false);
            }
            menu.addItem(&item);
        };
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        add(
            &menu,
            &Row::link(text!("Открыть главное окно PawCommander"), Intent::Focus),
            &mut targets,
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for group in &model.groups {
            let parent = NSMenuItem::new(mtm);
            parent.setTitle(&NSString::from_str(&group.title));
            parent.setEnabled(true);
            let submenu = NSMenu::new(mtm);
            submenu.setAutoenablesItems(false);
            for row in &group.rows {
                add(&submenu, row, &mut targets);
            }
            submenu.addItem(&NSMenuItem::separatorItem(mtm));
            for row in &group.links {
                add(&submenu, row, &mut targets);
            }
            parent.setSubmenu(Some(&submenu));
            menu.addItem(&parent);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add(
            &menu,
            &Row::link(text!("Скрыть значок в строке меню"), Intent::Hide),
            &mut targets,
        );
        add(
            &menu,
            &Row::link(text!("Выйти из PawCommander"), Intent::Quit),
            &mut targets,
        );
        // SAFETY: the retained item is live on the main thread. AppKit
        // retains the new menu before the old targets are released.
        if !unsafe { paw_menu_bar_update(self.item.as_ptr(), &*menu, model.badge) } {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        self.targets = targets;
        self.model = Some(model);
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: mtm and the non-Send handle keep destruction on AppKit's
        // main thread. This consumes the installation's only retained token.
        unsafe { paw_menu_bar_remove(self.item.as_ptr()) };
    }
}
