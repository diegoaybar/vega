//! Subtitles generated from speech, as part of the controller.
//!
//! A job covers one file: it prepares the speech model (downloading it if
//! needed), then runs decode-and-transcribe segments (see src/speech.rs)
//! where the viewer needs them, keeps the cues, and shows them as an external
//! mpv subtitle track ("English (generated)") written to a temporary SRT
//! file. Because it is a real track, translation and the study line work on
//! it like on any other. New cues are added by loading the rewritten file as
//! a new track and removing the old one, keeping its primary or secondary slot.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2_foundation::NSLocale;

use super::{format_time, Controller};
use crate::i18n::{tr, trf, T};
use crate::settings::Settings;
use crate::speech::{self, Coverage, Cue, Plan, Prepared, Running, Segment, SegmentEvent, Source};
use crate::sys::main_async;

/// Rewrite the track at least this often while new cues arrive.
const WRITE_EVERY: Duration = Duration::from_secs(20);
/// New cues starting this close to the playhead are shown at once.
const URGENT: f64 = 30.0;
const TICK: Duration = Duration::from_secs(1);
/// Seconds of audio without a single word before suggesting another language.
const NOTHING_HEARD: f64 = 120.0;

static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Preparing,
    Downloading(f64),
    Running,
}

#[derive(Default)]
pub struct SpeechSubs {
    job: Option<Job>,
}

struct Job {
    id: u64,
    /// Spoken language code ("en", "ja", "zh-Hant").
    language: String,
    /// The locale the model was prepared for, once ready.
    locale: Option<String>,
    source: Source,
    /// Main player's audio track when the job started.
    aid: String,
    phase: Phase,
    /// Select the track when it first appears.
    select: bool,
    cues: Vec<Cue>,
    coverage: Coverage,
    segment: Option<Segment>,
    /// Identifies `segment` in its events.
    segment_key: u64,
    running: Option<Running>,
    path: PathBuf,
    track: Option<i64>,
    dirty: bool,
    urgent: bool,
    written: Instant,
    ticking: Arc<AtomicBool>,
    reported_failure: bool,
    /// The language was guessed ("auto") rather than chosen.
    guessed: bool,
    hinted: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.ticking.store(false, Ordering::Release);
        if let Some(s) = self.segment.take() {
            s.cancel();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Whether a file's subtitle tracks make generating unnecessary. With the
/// language on "auto" any subtitle track counts; with a chosen language only
/// a track in that language (or one with no language tag) does.
pub fn has_wanted_subs(track_langs: &[String], setting: &str) -> bool {
    if setting == "auto" || setting.is_empty() {
        return !track_langs.is_empty();
    }
    let wanted = speech::base_language(setting);
    track_langs.iter().any(|l| {
        let short = crate::translate::short_language(l);
        short.is_empty() || speech::base_language(&short) == wanted
    })
}

extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

/// Deletes track files left by Vega processes that ended without cleaning up.
fn remove_stale_files() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = stale_pid(&name) else { continue };
        if pid != std::process::id() as i32 && unsafe { kill(pid, 0) } != 0 {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The process id in a "vega-speech-<pid>-<job>.srt" file name.
fn stale_pid(name: &str) -> Option<i32> {
    let rest = name.strip_prefix("vega-speech-")?.strip_suffix(".srt")?;
    rest.split_once('-')?.0.parse().ok()
}

impl SpeechSubs {
    /// Drops the job without touching mpv (used at shutdown).
    pub fn stop_now(&mut self) {
        self.job = None;
    }
}

impl Controller {
    fn preferred_languages() -> Vec<String> {
        NSLocale::preferredLanguages().iter().map(|l| l.to_string()).collect()
    }

    /// Subtitle tracks of the file, by language, leaving out our own.
    fn foreign_sub_langs(&self) -> Vec<String> {
        let ours = self.speech.borrow().job.as_ref().map(|j| j.path.to_string_lossy().into_owned());
        let count = self.mpv.get_i64("track-list/count").unwrap_or(0);
        (0..count)
            .filter_map(|i| {
                let p = |f: &str| format!("track-list/{i}/{f}");
                if self.mpv.get_string(&p("type")).as_deref() != Some("sub") {
                    return None;
                }
                let external = self.mpv.get_string(&p("external-filename"));
                if external.is_some() && external == ours {
                    return None;
                }
                Some(self.mpv.get_string(&p("lang")).unwrap_or_default())
            })
            .collect()
    }

    /// A file finished loading: start generating if the setting asks for it.
    pub(super) fn speech_file_loaded(&self) {
        self.stop_speech();
        let setting = self.settings.borrow().speech_language.clone();
        if !self.settings.borrow().speech_subs || has_wanted_subs(&self.foreign_sub_langs(), &setting) {
            return;
        }
        let select = self.mpv.get_string("sid").as_deref().is_none_or(|s| s == "no");
        self.start_speech(select);
    }

    pub(super) fn speech_active(&self) -> bool {
        self.speech.borrow().job.is_some()
    }

    /// Ends the current job and removes its track.
    pub(super) fn stop_speech(&self) {
        let job = self.speech.borrow_mut().job.take();
        if let Some(job) = job {
            if let Some(id) = job.track {
                if self.mpv.get_i64("track-list/count").is_some() {
                    self.command(&["sub-remove", &id.to_string()]);
                }
            }
            drop(job);
            self.refresh_speech_status();
        }
    }

    /// Starts a job for the current file. `select` shows the track once it exists.
    pub(super) fn start_speech(&self, select: bool) {
        self.stop_speech();
        if !speech::available() {
            self.show_toast(tr(T::SpeechNeedsMacos), 5.0);
            return;
        }
        let aid = self.mpv.get_string("aid").unwrap_or_default();
        if aid.is_empty() || aid == "no" {
            return;
        }
        let external = self.mpv.get_bool("current-tracks/audio/external").unwrap_or(false);
        let source = if external {
            let Some(path) = self.mpv.get_string("current-tracks/audio/external-filename") else { return };
            Source { path, aid: "auto".into() }
        } else {
            let Some(path) = self.mpv.get_string("stream-open-filename").or_else(|| self.mpv.get_string("path")) else {
                return;
            };
            let id =
                self.mpv.get_i64("current-tracks/audio/id").map(|i| i.to_string()).unwrap_or_else(|| "auto".into());
            Source { path, aid: id }
        };
        let track_lang = self.mpv.get_string("current-tracks/audio/lang").unwrap_or_default();
        let setting = self.settings.borrow().speech_language.clone();
        let language = speech::resolve_language(&setting, &track_lang, &Self::preferred_languages());
        remove_stale_files();
        let id = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("vega-speech-{}-{id}.srt", std::process::id()));
        let ticking = Arc::new(AtomicBool::new(true));
        self.speech.borrow_mut().job = Some(Job {
            id,
            language: language.clone(),
            locale: None,
            source,
            aid,
            phase: Phase::Preparing,
            select,
            cues: Vec::new(),
            coverage: Coverage::default(),
            segment: None,
            segment_key: 0,
            running: None,
            path,
            track: None,
            dirty: false,
            urgent: false,
            written: Instant::now(),
            ticking,
            reported_failure: false,
            guessed: setting == "auto",
            hinted: false,
        });
        self.refresh_speech_status();
        speech::prepare(&language, move |p| {
            main_async(move || crate::ui::with_controller(|c| c.speech_prepared(id, p)));
        });
    }

    fn speech_prepared(&self, id: u64, prepared: Prepared) {
        let language = {
            let mut s = self.speech.borrow_mut();
            let Some(job) = s.job.as_mut().filter(|j| j.id == id) else { return };
            match &prepared {
                // A last progress report can arrive after Ready.
                Prepared::Progress(_) if job.locale.is_some() => return,
                Prepared::Progress(f) => job.phase = Phase::Downloading(*f),
                Prepared::Ready(locale) => {
                    job.locale = Some(locale.clone());
                    job.phase = Phase::Running;
                }
                Prepared::Unsupported(_) | Prepared::Unavailable | Prepared::Failed(_) => {}
            }
            speech::language_name(&job.language)
        };
        match prepared {
            Prepared::Progress(f) => {
                self.show_toast(&trf(T::SpeechDownloading, &format!("{:.0}%", f * 100.0)), 30.0);
            }
            Prepared::Ready(_) => {
                self.show_toast(&trf(T::SpeechGenerating, &language), 3.0);
                self.start_speech_ticker(id);
                self.speech_tick();
            }
            Prepared::Unsupported(_) => {
                self.speech.borrow_mut().job = None;
                self.show_toast(&trf(T::SpeechUnsupported, &language), 5.0);
            }
            Prepared::Unavailable => {
                self.speech.borrow_mut().job = None;
                self.show_toast(tr(T::SpeechNeedsMacos), 5.0);
            }
            Prepared::Failed(e) => {
                self.speech.borrow_mut().job = None;
                self.show_toast(&trf(T::SpeechFailed, &e), 6.0);
            }
        }
        self.refresh_speech_status();
    }

    fn start_speech_ticker(&self, id: u64) {
        let Some(ticking) = self.speech.borrow().job.as_ref().map(|j| Arc::clone(&j.ticking)) else { return };
        let spawned = std::thread::Builder::new().name("vega-speech-tick".into()).spawn(move || {
            while ticking.load(Ordering::Acquire) {
                std::thread::sleep(TICK);
                main_async(move || {
                    crate::ui::with_controller(|c| {
                        if c.speech.borrow().job.as_ref().is_some_and(|j| j.id == id) {
                            c.speech_tick();
                        }
                    })
                });
            }
        });
        if let Err(e) = spawned {
            eprintln!("vega: speech ticker: {e}");
        }
    }

    fn speech_track_selected(&self, track: i64) -> bool {
        let id = track.to_string();
        [self.mpv.get_string("sid"), self.mpv.get_string("secondary-sid")].iter().any(|s| s.as_deref() == Some(&id))
    }

    /// Decides whether a segment should run and where; writes new cues.
    pub(super) fn speech_tick(&self) {
        let Some((locale, aid, track)) =
            self.speech.borrow().job.as_ref().and_then(|j| Some((j.locale.clone()?, j.aid.clone(), j.track)))
        else {
            return;
        };
        if self.mpv.get_string("aid").is_some_and(|a| a != aid) {
            // Another audio track, maybe another language: start over.
            self.start_speech(track.is_some_and(|t| self.speech_track_selected(t)));
            return;
        }
        let playhead = self.mpv.get_f64("time-pos").unwrap_or(0.0);
        let duration = self.mpv.get_f64("duration").filter(|d| *d > 0.0);
        let wanted = track.is_none_or(|t| self.speech_track_selected(t));
        let decision = {
            let s = self.speech.borrow();
            let Some(job) = s.job.as_ref() else { return };
            speech::plan(&job.coverage, job.running, playhead, duration, wanted)
        };
        match decision {
            Plan::Keep => {}
            Plan::Stop => {
                let mut s = self.speech.borrow_mut();
                if let Some(job) = s.job.as_mut() {
                    job.segment = None;
                    job.running = None;
                }
            }
            Plan::Start { at, until } => self.start_segment(&locale, at, until),
        }
        let write = {
            let s = self.speech.borrow();
            s.job.as_ref().is_some_and(|j| j.dirty && (j.urgent || j.written.elapsed() >= WRITE_EVERY))
        };
        if write {
            self.write_speech_track();
        }
        self.refresh_speech_status();
    }

    fn start_segment(&self, locale: &str, at: f64, until: Option<f64>) {
        let (job_id, source) = {
            let s = self.speech.borrow();
            let Some(job) = s.job.as_ref() else { return };
            (job.id, job.source.clone())
        };
        static NEXT_SEGMENT: AtomicU64 = AtomicU64::new(1);
        let key = NEXT_SEGMENT.fetch_add(1, Ordering::Relaxed);
        let segment = Segment::spawn(source, at, until, locale, Arc::clone(&self.mpv), move |event| {
            main_async(move || crate::ui::with_controller(|c| c.speech_segment_event(job_id, key, at, event)));
        });
        let mut s = self.speech.borrow_mut();
        if let Some(job) = s.job.as_mut().filter(|j| j.id == job_id) {
            job.segment = Some(segment);
            job.running = Some(Running { start: at, position: at });
            job.segment_key = key;
        }
    }

    fn speech_segment_event(&self, job_id: u64, key: u64, start: f64, event: SegmentEvent) {
        let playhead = self.mpv.get_f64("time-pos").unwrap_or(0.0);
        let mut failure = None;
        let mut finished = false;
        let mut nothing_heard = None;
        {
            let mut s = self.speech.borrow_mut();
            let Some(job) = s.job.as_mut().filter(|j| j.id == job_id) else { return };
            let current = job.segment_key == key && job.segment.is_some();
            match event {
                SegmentEvent::Runs(runs) => {
                    let new = speech::cues(&runs);
                    if let Some(last) = runs.last() {
                        job.coverage.add(start, last.end);
                    }
                    if new.iter().any(|c| c.end >= playhead - 1.0 && c.start <= playhead + URGENT) {
                        job.urgent = true;
                    }
                    if !new.is_empty() {
                        job.dirty = true;
                        speech::merge_cues(&mut job.cues, new);
                    }
                }
                SegmentEvent::Position(p) => {
                    if current {
                        job.running = Some(Running { start, position: p });
                    }
                    if job.cues.is_empty() && !job.hinted && p - start >= NOTHING_HEARD {
                        job.hinted = true;
                        nothing_heard = Some((job.guessed, speech::language_name(&job.language)));
                    }
                }
                SegmentEvent::Failed(e) => {
                    eprintln!("vega: speech: {e}");
                    if !job.reported_failure && job.cues.is_empty() {
                        job.reported_failure = true;
                        failure = Some(e);
                    }
                }
                SegmentEvent::Done { reached, cancelled } => {
                    if !cancelled {
                        job.coverage.add(start, reached);
                    }
                    if current {
                        job.segment = None;
                        job.running = None;
                        finished = true;
                        job.urgent |= job.dirty;
                    }
                }
            }
        }
        if let Some(e) = failure {
            self.show_toast(&trf(T::SpeechFailed, &e), 6.0);
        }
        if let Some((guessed, language)) = nothing_heard {
            // Usually the wrong language (or music): say so, and where to change it.
            self.show_toast(&trf(T::SpeechNothingHeard, &language), 8.0);
            if guessed {
                self.show_action_button(
                    tr(T::SpeechChooseLanguage),
                    super::ActionKind::OpenSettings(crate::ui::settings_window::SettingsTab::Subtitles),
                    12.0,
                );
            }
        }
        let urgent = self.speech.borrow().job.as_ref().is_some_and(|j| j.urgent && j.dirty);
        if urgent {
            self.write_speech_track();
        }
        if finished {
            self.speech_tick();
        }
        self.refresh_speech_status();
    }

    /// Writes the cues to the SRT file and (re)loads it as a track.
    fn write_speech_track(&self) {
        let (path, text, old, select, title, lang) = {
            let mut s = self.speech.borrow_mut();
            let Some(job) = s.job.as_mut() else { return };
            job.dirty = false;
            job.urgent = false;
            job.written = Instant::now();
            if job.cues.is_empty() {
                return;
            }
            let title = trf(T::GeneratedTrack, &speech::language_name(&job.language));
            let lang = speech::base_language(&job.language);
            (job.path.clone(), speech::srt(&job.cues), job.track, std::mem::take(&mut job.select), title, lang)
        };
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("vega: {}: {e}", path.display());
            return;
        }
        let path_str = path.to_string_lossy().into_owned();
        let (primary, secondary) = match old {
            Some(id) => {
                let id = id.to_string();
                (
                    self.mpv.get_string("sid").as_deref() == Some(&id),
                    self.mpv.get_string("secondary-sid").as_deref() == Some(&id),
                )
            }
            None => (select, false),
        };
        if let Err(e) = self.mpv.command(&["sub-add", &path_str, "auto", &title, &lang]) {
            eprintln!("vega: {e}");
            return;
        }
        let Some(new) = self.track_with_file(&path_str) else { return };
        if primary {
            let _ = self.mpv.command(&["set", "sid", &new.to_string()]);
        }
        if secondary {
            let _ = self.mpv.command(&["set", "secondary-sid", &new.to_string()]);
        }
        if let Some(old) = old {
            let _ = self.mpv.command(&["sub-remove", &old.to_string()]);
        }
        if let Some(job) = self.speech.borrow_mut().job.as_mut() {
            job.track = Some(new);
        }
    }

    /// Id of the newest subtitle track loaded from `path`.
    fn track_with_file(&self, path: &str) -> Option<i64> {
        let count = self.mpv.get_i64("track-list/count").unwrap_or(0);
        (0..count)
            .filter(|i| {
                self.mpv.get_string(&format!("track-list/{i}/type")).as_deref() == Some("sub")
                    && self.mpv.get_string(&format!("track-list/{i}/external-filename")).as_deref() == Some(path)
            })
            .filter_map(|i| self.mpv.get_i64(&format!("track-list/{i}/id")))
            .max()
    }

    /// A line describing the job, for the subtitle menu and Settings.
    pub(super) fn speech_status(&self) -> Option<String> {
        let s = self.speech.borrow();
        let job = s.job.as_ref()?;
        Some(match &job.phase {
            Phase::Preparing => tr(T::SpeechPreparing).to_owned(),
            Phase::Downloading(f) => trf(T::SpeechDownloading, &format!("{:.0}%", f * 100.0)),
            Phase::Running => {
                let playhead = self.mpv.get_f64("time-pos").unwrap_or(0.0);
                let reached = job.running.map(|r| r.position).unwrap_or(0.0).max(job.coverage.frontier(playhead));
                trf(T::SpeechProgress, &format_time(reached))
            }
        })
    }

    pub(super) fn refresh_speech_status(&self) {
        let text = self.speech_status().unwrap_or_default();
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.set_speech_status(&text);
        }
    }

    /// The subtitle menu's toggle: on starts for this file now and keeps the
    /// setting on; off stops and turns the setting off.
    pub(super) fn toggle_speech(&self) {
        let mut next = self.settings.borrow().clone();
        if self.speech_active() {
            next.speech_subs = false;
            self.replace_settings(next);
        } else if !next.speech_subs {
            next.speech_subs = true;
            self.replace_settings(next);
        } else {
            self.start_speech(true);
        }
    }

    pub(super) fn apply_speech_settings(&self, previous: &Settings) {
        let next = self.settings.borrow().clone();
        let has_media = self.state.borrow().has_media && self.mpv.get_string("path").is_some();
        if !next.speech_subs {
            self.stop_speech();
        } else if has_media && (!previous.speech_subs || previous.speech_language != next.speech_language) {
            // Turned on (or the language changed) by hand: start for this file.
            let was_selected = self
                .speech
                .borrow()
                .job
                .as_ref()
                .and_then(|j| j.track)
                .map(|t| self.speech_track_selected(t))
                .unwrap_or(true);
            self.start_speech(was_selected);
        }
        self.refresh_speech_status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deciding_when_subs_are_missing() {
        let langs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!has_wanted_subs(&[], "auto"));
        assert!(has_wanted_subs(&langs(&["eng"]), "auto"));
        assert!(!has_wanted_subs(&langs(&["eng"]), "ja"));
        assert!(has_wanted_subs(&langs(&["eng", "jpn"]), "ja"));
        assert!(has_wanted_subs(&langs(&[""]), "ja"));
        assert!(has_wanted_subs(&langs(&["chi"]), "zh-Hant"));
    }

    #[test]
    fn stale_file_names() {
        assert_eq!(stale_pid("vega-speech-6814-1.srt"), Some(6814));
        assert_eq!(stale_pid("vega-speech-x-1.srt"), None);
        assert_eq!(stale_pid("other.srt"), None);
    }
}
