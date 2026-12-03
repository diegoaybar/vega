mod bridge;
mod controller;
mod keys;
mod menu;
mod nowplaying;
mod plugins;
mod review;
mod settings_window;
mod study;
mod transcript;
mod widgets;
mod wordcard;

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, MainThreadMarker};
use objc2_app_kit::{NSAppearance, NSApplication, NSApplicationActivationPolicy, NSMenu};
use objc2_foundation::{NSLocale, NSString};

use crate::cli::LaunchOptions;
use crate::config::Paths;
use bridge::Bridge;
use controller::Controller;

struct Launch {
    options: LaunchOptions,
    paths: Paths,
    bridge: Retained<Bridge>,
    plugins_menu: Retained<NSMenu>,
}

thread_local! {
    static CONTROLLER: OnceCell<Rc<Controller>> = const { OnceCell::new() };
    static LAUNCH: RefCell<Option<Launch>> = const { RefCell::new(None) };
    static PENDING_URLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static LAUNCHED: Cell<bool> = const { Cell::new(false) };
    static EXIT_CODE: Cell<i32> = const { Cell::new(0) };
}

pub(crate) fn with_controller(f: impl FnOnce(&Controller)) {
    if let Some(c) = CONTROLLER.with(|c| c.get().cloned()) {
        f(&c);
    }
}

pub(crate) fn set_exit_code(code: i32) {
    EXIT_CODE.with(|c| c.set(code));
}

pub fn run(options: LaunchOptions, paths: Paths) -> i32 {
    let mtm = MainThreadMarker::new().expect("Vega must start on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let dark = NSAppearance::appearanceNamed(&NSString::from_str("NSAppearanceNameDarkAqua"));
    app.setAppearance(dark.as_deref());

    let settings = crate::settings::Settings::load(&paths.config_dir);
    let preferred: Vec<String> = NSLocale::preferredLanguages().iter().map(|l| l.to_string()).collect();
    crate::i18n::set_language(crate::i18n::resolve(&settings.language, &preferred));

    let bridge = Bridge::new(mtm);
    app.setDelegate(Some(bridge.as_app_delegate()));
    let target: &AnyObject = &bridge;
    let menus = menu::install(mtm, &app, target);
    LAUNCH.with(|l| {
        *l.borrow_mut() = Some(Launch { options, paths, bridge: bridge.clone(), plugins_menu: menus.plugins })
    });

    app.run();
    EXIT_CODE.with(Cell::get)
}

fn app_did_finish_launching() {
    let Some(launch) = LAUNCH.with(|l| l.borrow_mut().take()) else { return };
    let mtm = MainThreadMarker::new().expect("main thread");
    LAUNCHED.with(|l| l.set(true));

    let mut files = launch.options.files.clone();
    let from_command_line = !files.is_empty();
    if files.is_empty() {
        files = PENDING_URLS.with(|p| std::mem::take(&mut *p.borrow_mut()));
    }
    PENDING_URLS.with(|p| p.borrow_mut().clear());

    let controller = match Controller::new(mtm, launch.options, launch.paths, launch.bridge, launch.plugins_menu) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("vega: {e}");
            set_exit_code(1);
            NSApplication::sharedApplication(mtm).terminate(None);
            return;
        }
    };
    CONTROLLER.with(|c| {
        let _ = c.set(Rc::clone(&controller));
    });
    controller.set_auto_quit(from_command_line);
    controller.drain_events();

    let app = NSApplication::sharedApplication(mtm);
    unsafe {
        let _: () = msg_send![&*app, activateIgnoringOtherApps: true];
    }

    if files.is_empty() {
        controller.show_empty_state();
        controller.open_panel();
    } else {
        controller.load_files(&files, false);
    }
    controller.start_update_check();
}

fn app_open_urls(urls: Vec<String>) {
    if urls.is_empty() {
        return;
    }
    if !LAUNCHED.with(Cell::get) {
        PENDING_URLS.with(|p| p.borrow_mut().extend(urls));
        return;
    }
    with_controller(|c| c.load_files(&urls, false));
}

fn app_will_terminate() {
    let code = CONTROLLER.with(|c| c.get().map(|c| c.shutdown()));
    if let Some(code) = code {
        if EXIT_CODE.with(Cell::get) == 0 {
            set_exit_code(code);
        }
    }
    std::process::exit(EXIT_CODE.with(Cell::get));
}
