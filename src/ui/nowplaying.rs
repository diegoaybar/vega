use std::ptr::NonNull;

use block2::RcBlock;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSArray, NSMutableDictionary, NSNumber, NSString};

use crate::ui::with_controller;

#[link(name = "MediaPlayer", kind = "framework")]
extern "C" {
    static MPMediaItemPropertyTitle: &'static NSString;
    static MPMediaItemPropertyPlaybackDuration: &'static NSString;
    static MPNowPlayingInfoPropertyElapsedPlaybackTime: &'static NSString;
    static MPNowPlayingInfoPropertyPlaybackRate: &'static NSString;
}

#[derive(Debug, Clone, Copy)]
pub enum Remote {
    Toggle,
    Play,
    Pause,
    SkipForward,
    SkipBackward,
    Seek(f64),
    Next,
    Previous,
}

const STATE_PLAYING: usize = 1;
const STATE_PAUSED: usize = 2;
const STATE_STOPPED: usize = 3;

pub struct NowPlaying {
    info_center: Retained<AnyObject>,
}

impl NowPlaying {
    pub fn install() -> Option<Self> {
        let center_cls = AnyClass::get(c"MPRemoteCommandCenter")?;
        let info_cls = AnyClass::get(c"MPNowPlayingInfoCenter")?;
        unsafe {
            let center: Retained<AnyObject> = msg_send![center_cls, sharedCommandCenter];
            let simple: [(&str, Remote); 7] = [
                ("togglePlayPauseCommand", Remote::Toggle),
                ("playCommand", Remote::Play),
                ("pauseCommand", Remote::Pause),
                ("skipForwardCommand", Remote::SkipForward),
                ("skipBackwardCommand", Remote::SkipBackward),
                ("nextTrackCommand", Remote::Next),
                ("previousTrackCommand", Remote::Previous),
            ];
            for (getter, action) in simple {
                let cmd = command(&center, getter);
                if matches!(action, Remote::SkipForward | Remote::SkipBackward) {
                    let ten = NSNumber::new_f64(10.0);
                    let intervals = NSArray::from_slice(&[&*ten]);
                    let _: () = msg_send![&*cmd, setPreferredIntervals: &*intervals];
                }
                let block = RcBlock::new(move |_event: NonNull<AnyObject>| -> isize {
                    with_controller(|c| c.remote(action));
                    0
                });
                let _: Retained<AnyObject> = msg_send![&*cmd, addTargetWithHandler: &*block];
            }
            let seek = command(&center, "changePlaybackPositionCommand");
            let block = RcBlock::new(|event: NonNull<AnyObject>| -> isize {
                let position: f64 = msg_send![event.as_ref(), positionTime];
                with_controller(|c| c.remote(Remote::Seek(position)));
                0
            });
            let _: Retained<AnyObject> = msg_send![&*seek, addTargetWithHandler: &*block];

            let info_center: Retained<AnyObject> = msg_send![info_cls, defaultCenter];
            Some(NowPlaying { info_center })
        }
    }

    pub fn update(&self, title: &str, duration: f64, position: f64, rate: f64, playing: bool) {
        unsafe {
            let info: Retained<NSMutableDictionary<NSString, AnyObject>> = NSMutableDictionary::new();
            let put = |key: &NSString, value: &AnyObject| {
                let _: () = msg_send![&*info, setObject: value, forKey: key];
            };
            let title = NSString::from_str(title);
            put(MPMediaItemPropertyTitle, &title);
            if duration.is_finite() && duration > 0.0 {
                put(MPMediaItemPropertyPlaybackDuration, &NSNumber::new_f64(duration));
            }
            put(MPNowPlayingInfoPropertyElapsedPlaybackTime, &NSNumber::new_f64(position.max(0.0)));
            put(MPNowPlayingInfoPropertyPlaybackRate, &NSNumber::new_f64(if playing { rate } else { 0.0 }));
            let _: () = msg_send![&*self.info_center, setNowPlayingInfo: &*info];
            let state = if playing { STATE_PLAYING } else { STATE_PAUSED };
            let _: () = msg_send![&*self.info_center, setPlaybackState: state];
        }
    }

    pub fn clear(&self) {
        unsafe {
            let _: () = msg_send![&*self.info_center, setNowPlayingInfo: Option::<&AnyObject>::None];
            let _: () = msg_send![&*self.info_center, setPlaybackState: STATE_STOPPED];
        }
    }
}

unsafe fn command(center: &AnyObject, getter: &str) -> Retained<AnyObject> {
    let sel = objc2::runtime::Sel::register(&std::ffi::CString::new(getter).unwrap());
    let cmd: Retained<AnyObject> = msg_send![center, performSelector: sel];
    cmd
}
