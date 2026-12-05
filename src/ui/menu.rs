use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::NSString;

use crate::i18n::{tr, T};

pub fn item(
    mtm: MainThreadMarker,
    title: &str,
    action: Option<Sel>,
    key: &str,
    modifiers: NSEventModifierFlags,
    target: Option<&AnyObject>,
) -> Retained<NSMenuItem> {
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    };
    if !key.is_empty() {
        item.setKeyEquivalentModifierMask(modifiers);
    }
    if let Some(t) = target {
        unsafe { item.setTarget(Some(t)) };
    }
    item
}

fn submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    let holder = item(mtm, title, None, "", NSEventModifierFlags::empty(), None);
    holder.setSubmenu(Some(&menu));
    bar.addItem(&holder);
    menu
}

pub struct Menus {
    pub plugins: Retained<NSMenu>,
}

pub fn install(mtm: MainThreadMarker, app: &NSApplication, target: &AnyObject) -> Menus {
    let cmd = NSEventModifierFlags::Command;
    let shift = NSEventModifierFlags::Shift;
    let none = NSEventModifierFlags::empty();
    let bar = NSMenu::new(mtm);

    let app_menu = submenu(mtm, &bar, "Vega");
    app_menu.addItem(&item(mtm, tr(T::About), Some(sel!(orderFrontStandardAboutPanel:)), "", none, None));
    app_menu.addItem(&item(mtm, tr(T::CheckForUpdates), Some(sel!(checkForUpdates:)), "", none, Some(target)));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&item(mtm, tr(T::Settings), Some(sel!(showSettings:)), ",", cmd, Some(target)));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&item(mtm, tr(T::Hide), Some(sel!(hide:)), "h", cmd, None));
    app_menu.addItem(&item(
        mtm,
        tr(T::HideOthers),
        Some(sel!(hideOtherApplications:)),
        "h",
        cmd | NSEventModifierFlags::Option,
        None,
    ));
    app_menu.addItem(&item(mtm, tr(T::ShowAll), Some(sel!(unhideAllApplications:)), "", none, None));
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&item(mtm, tr(T::Quit), Some(sel!(terminate:)), "q", cmd, None));

    let file = submenu(mtm, &bar, tr(T::File));
    file.addItem(&item(mtm, tr(T::Open), Some(sel!(openDocument:)), "o", cmd, Some(target)));
    file.addItem(&item(mtm, tr(T::OpenUrl), Some(sel!(openURLAction:)), "o", cmd | shift, Some(target)));
    file.addItem(&NSMenuItem::separatorItem(mtm));
    file.addItem(&item(mtm, tr(T::Close), Some(sel!(performClose:)), "w", cmd, None));

    let playback = submenu(mtm, &bar, tr(T::Playback));
    playback.addItem(&item(mtm, tr(T::PlayPause), Some(sel!(togglePlay:)), "p", cmd, Some(target)));
    playback.addItem(&item(mtm, tr(T::JumpBack), Some(sel!(skipBack:)), "[", cmd, Some(target)));
    playback.addItem(&item(mtm, tr(T::JumpForward), Some(sel!(skipForward:)), "]", cmd, Some(target)));
    playback.addItem(&NSMenuItem::separatorItem(mtm));
    playback.addItem(&item(mtm, tr(T::TakeScreenshot), Some(sel!(takeScreenshot:)), "s", cmd | shift, Some(target)));

    // Text fields only get ⌘C, ⌘V, ⌘A and ⌘Z through these items.
    let edit = submenu(mtm, &bar, tr(T::Edit));
    edit.addItem(&item(mtm, tr(T::Undo), Some(sel!(undo:)), "z", cmd, None));
    edit.addItem(&item(mtm, tr(T::Redo), Some(sel!(redo:)), "z", cmd | shift, None));
    edit.addItem(&NSMenuItem::separatorItem(mtm));
    edit.addItem(&item(mtm, tr(T::Cut), Some(sel!(cut:)), "x", cmd, None));
    edit.addItem(&item(mtm, tr(T::Copy), Some(sel!(copy:)), "c", cmd, None));
    edit.addItem(&item(mtm, tr(T::Paste), Some(sel!(paste:)), "v", cmd, None));
    edit.addItem(&item(mtm, tr(T::SelectAll), Some(sel!(selectAll:)), "a", cmd, None));

    let window = submenu(mtm, &bar, tr(T::Window));
    window.addItem(&item(mtm, tr(T::Minimize), Some(sel!(performMiniaturize:)), "m", cmd, None));
    window.addItem(&item(mtm, tr(T::FloatOnTop), Some(sel!(toggleFloat:)), "t", cmd | shift, Some(target)));
    window.addItem(&item(
        mtm,
        tr(T::EnterFullScreen),
        Some(sel!(toggleFullScreen:)),
        "f",
        cmd | NSEventModifierFlags::Control,
        None,
    ));
    app.setWindowsMenu(Some(&window));

    let plugins = submenu(mtm, &bar, tr(T::Plugins));
    plugins.addItem(&item(mtm, tr(T::OpenPluginsFolder), Some(sel!(openPluginsFolder:)), "", none, Some(target)));
    plugins.addItem(&NSMenuItem::separatorItem(mtm));

    app.setMainMenu(Some(&bar));
    Menus { plugins }
}
