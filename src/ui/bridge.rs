use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationDelegate, NSEvent, NSMenuItem, NSPopoverDelegate, NSResponder, NSTrackingArea, NSView,
    NSWindowDelegate,
};
use objc2_foundation::{NSArray, NSNotification, NSPoint, NSRect, NSSize, NSString, NSURL};

const TRACKING_MOUSE_ENTERED_AND_EXITED: usize = 0x01;
const TRACKING_MOUSE_MOVED: usize = 0x02;
const TRACKING_ACTIVE_ALWAYS: usize = 0x80;
const TRACKING_IN_VISIBLE_RECT: usize = 0x200;
const TRACKING_OPTIONS: usize =
    TRACKING_MOUSE_ENTERED_AND_EXITED | TRACKING_MOUSE_MOVED | TRACKING_ACTIVE_ALWAYS | TRACKING_IN_VISIBLE_RECT;

use crate::ui::{app_did_finish_launching, app_open_urls, app_will_terminate, with_controller};

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaBridge"]
    pub struct Bridge;

    unsafe impl NSObjectProtocol for Bridge {}

    unsafe impl NSApplicationDelegate for Bridge {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _n: &NSNotification) {
            app_did_finish_launching();
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _n: &NSNotification) {
            app_will_terminate();
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn terminate_after_last_window(&self, _app: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _app: &NSApplication, urls: &NSArray<NSURL>) {
            let list: Vec<String> = urls
                .iter()
                .filter_map(|u| if u.isFileURL() { u.path().map(|p| p.to_string()) } else { u.absoluteString().map(|s| s.to_string()) })
                .collect();
            app_open_urls(list);
        }
    }

    unsafe impl NSWindowDelegate for Bridge {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _n: &NSNotification) {
            let mtm = MainThreadMarker::from(self);
            NSApplication::sharedApplication(mtm).terminate(None);
        }

        #[unsafe(method(windowDidEnterFullScreen:))]
        fn did_enter_fullscreen(&self, _n: &NSNotification) {
            with_controller(|c| c.fullscreen_changed(true));
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn did_exit_fullscreen(&self, _n: &NSNotification) {
            with_controller(|c| c.fullscreen_changed(false));
        }

        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn occlusion_changed(&self, _n: &NSNotification) {
            with_controller(|c| c.occlusion_changed());
        }

        #[unsafe(method(windowDidChangeBackingProperties:))]
        fn backing_changed(&self, _n: &NSNotification) {
            with_controller(|c| c.layout());
        }

        #[unsafe(method(windowDidChangeScreen:))]
        fn screen_changed(&self, _n: &NSNotification) {
            with_controller(|c| c.screen_changed());
        }
    }

    unsafe impl NSPopoverDelegate for Bridge {
        #[unsafe(method(popoverDidClose:))]
        fn popover_did_close(&self, _n: &NSNotification) {
            with_controller(|c| c.study_popover_closed());
        }
    }

    impl Bridge {
        #[unsafe(method(studyLookUp:))]
        fn study_look_up(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.study_look_up());
        }

        #[unsafe(method(studyCardTab:))]
        fn study_card_tab(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.study_card_tab());
        }

        #[unsafe(method(toggleTranscript:))]
        fn toggle_transcript(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.toggle_transcript());
        }

        #[unsafe(method(studyWordStatus:))]
        fn study_word_status(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.study_word_status());
        }

        #[unsafe(method(showReview:))]
        fn show_review(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.show_review());
        }

        #[unsafe(method(reviewReveal:))]
        fn review_reveal(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.review_reveal());
        }

        #[unsafe(method(reviewAnswer:))]
        fn review_answer(&self, sender: &objc2_app_kit::NSButton) {
            let tag = sender.tag();
            with_controller(|c| c.review_answer(tag));
        }

        #[unsafe(method(reviewAll:))]
        fn review_all(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.review_all());
        }

        #[unsafe(method(exportAnki:))]
        fn export_anki(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.export_anki());
        }

        #[unsafe(method(studyCopy:))]
        fn study_copy(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.study_copy());
        }

        #[unsafe(method(togglePlay:))]
        fn toggle_play(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.toggle_pause());
        }

        #[unsafe(method(skipBack:))]
        fn skip_back(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.seek_relative(-10.0));
        }

        #[unsafe(method(skipForward:))]
        fn skip_forward(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.seek_relative(10.0));
        }

        #[unsafe(method(toggleMute:))]
        fn toggle_mute(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.toggle_mute());
        }

        #[unsafe(method(showSubtitleMenu:))]
        fn show_subtitle_menu(&self, sender: Option<&NSView>) {
            with_controller(|c| c.show_track_menu("sub", sender));
        }

        #[unsafe(method(showAudioMenu:))]
        fn show_audio_menu(&self, sender: Option<&NSView>) {
            with_controller(|c| c.show_track_menu("audio", sender));
        }

        #[unsafe(method(showSpeedMenu:))]
        fn show_speed_menu(&self, sender: Option<&NSView>) {
            with_controller(|c| c.show_speed_menu(sender));
        }

        #[unsafe(method(selectSubtitle:))]
        fn select_subtitle(&self, sender: &NSMenuItem) {
            let id = sender.tag();
            with_controller(|c| c.select_track("sid", id));
        }

        #[unsafe(method(selectAudio:))]
        fn select_audio(&self, sender: &NSMenuItem) {
            let id = sender.tag();
            with_controller(|c| c.select_track("aid", id));
        }

        #[unsafe(method(selectSpeed:))]
        fn select_speed(&self, sender: &NSMenuItem) {
            let speed = sender.tag() as f64 / 100.0;
            with_controller(|c| c.set_speed(speed));
        }

        #[unsafe(method(toggleFloat:))]
        fn toggle_float(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.toggle_floating());
        }

        #[unsafe(method(pluginAction:))]
        fn plugin_action(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            with_controller(|c| c.run_plugin_action(tag));
        }

        #[unsafe(method(runAction:))]
        fn run_action(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.run_action_button());
        }

        #[unsafe(method(hideTick:))]
        fn hide_tick(&self, _timer: Option<&AnyObject>) {
            with_controller(|c| c.hide_tick());
        }

        #[unsafe(method(pollTick:))]
        fn poll_tick(&self, _timer: Option<&AnyObject>) {
            with_controller(|c| c.refresh_time());
        }

        #[unsafe(method(finishHide:))]
        fn finish_hide(&self, _arg: Option<&AnyObject>) {
            with_controller(|c| c.finish_hide());
        }

        #[unsafe(method(toastTimeout:))]
        fn toast_timeout(&self, _arg: Option<&AnyObject>) {
            with_controller(|c| c.hide_toast());
        }

        #[unsafe(method(actionTimeout:))]
        fn action_timeout(&self, _arg: Option<&AnyObject>) {
            with_controller(|c| c.hide_action_button());
        }

        #[unsafe(method(openDocument:))]
        fn open_document(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.open_panel());
        }

        #[unsafe(method(openURLAction:))]
        fn open_url_action(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.open_url_dialog());
        }

        #[unsafe(method(takeScreenshot:))]
        fn take_screenshot(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.command(&["screenshot"]));
        }

        #[unsafe(method(subtitleAction:))]
        fn subtitle_action(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            with_controller(|c| c.subtitle_action(tag));
        }

        #[unsafe(method(showSettings:))]
        fn show_settings(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.show_settings());
        }

        #[unsafe(method(settingsChanged:))]
        fn settings_changed(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.settings_changed());
        }

        #[unsafe(method(checkForUpdates:))]
        fn check_for_updates(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.check_for_updates(true));
        }

        #[unsafe(method(extensionChanged:))]
        fn extension_changed(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.extension_changed());
        }

        #[unsafe(method(extensionSelected:))]
        fn extension_selected(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.extension_selected());
        }

        #[unsafe(method(openExtensionLink:))]
        fn open_extension_link(&self, sender: &objc2_app_kit::NSButton) {
            let tag = sender.tag();
            with_controller(|c| c.open_extension_link(tag));
        }

        #[unsafe(method(openAnimeExtension:))]
        fn open_anime_extension(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| {
                c.show_settings_tab(crate::ui::settings_window::SettingsTab::Extensions("anime".into()))
            });
        }

        #[unsafe(method(openPluginsFolder:))]
        fn open_plugins_folder(&self, _sender: Option<&AnyObject>) {
            with_controller(|c| c.open_plugins_folder());
        }
    }
);

impl Bridge {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }

    pub fn as_app_delegate(&self) -> &ProtocolObject<dyn NSApplicationDelegate> {
        ProtocolObject::from_ref(self)
    }

    pub fn as_window_delegate(&self) -> &ProtocolObject<dyn NSWindowDelegate> {
        ProtocolObject::from_ref(self)
    }
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaRootView"]
    pub struct RootView;

    impl RootView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(layout))]
        fn layout(&self) {
            unsafe {
                let _: () = msg_send![super(self), layout];
            }
            with_controller(|c| c.layout());
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            with_controller(|c| c.layout());
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            with_controller(|c| c.key_down(event));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            with_controller(|c| c.pointer_moved(event));
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            with_controller(|c| c.pointer_activity());
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            with_controller(|c| c.pointer_exited());
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            with_controller(|c| c.mouse_down(event));
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            with_controller(|c| c.mouse_dragged(event));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            with_controller(|c| c.mouse_up(event));
        }

        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, _sender: &AnyObject) -> usize {
            1
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, sender: &AnyObject) -> bool {
            let files = dragged_files(sender);
            let accepted = !files.is_empty();
            if accepted {
                app_open_urls(files);
            }
            accepted
        }
    }
);

impl RootView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let view: Retained<Self> = unsafe { msg_send![Self::alloc(mtm), initWithFrame: frame] };
        let types = NSArray::from_retained_slice(&[NSString::from_str("public.file-url")]);
        unsafe {
            let _: () = msg_send![&*view, registerForDraggedTypes: &*types];
            let alloc: Allocated<AnyObject> = msg_send![NSTrackingArea::class(), alloc];
            let area: Retained<AnyObject> = msg_send![
                alloc,
                initWithRect: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
                options: TRACKING_OPTIONS,
                owner: &*view,
                userInfo: Option::<&AnyObject>::None
            ];
            let _: () = msg_send![&*view, addTrackingArea: &*area];
        }
        view
    }
}

fn dragged_files(sender: &AnyObject) -> Vec<String> {
    unsafe {
        let pasteboard: Retained<AnyObject> = msg_send![sender, draggingPasteboard];
        let items: Option<Retained<NSArray<AnyObject>>> = msg_send![&*pasteboard, pasteboardItems];
        let Some(items) = items else { return Vec::new() };
        let kind = NSString::from_str("public.file-url");
        items
            .iter()
            .filter_map(|item| {
                let s: Option<Retained<NSString>> = msg_send![&*item, stringForType: &*kind];
                let s = s?;
                let url = NSURL::URLWithString(&s)?;
                url.path().map(|p| p.to_string())
            })
            .collect()
    }
}
