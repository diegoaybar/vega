//! Subtitle sync, as part of the controller: picks the external subtitle
//! tracks to align, runs `crate::subsync` off the main thread, and swaps
//! each track for its corrected copy.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::Controller;
use crate::i18n::{tr, trf, T};
use crate::subsync::{self, Fit};
use crate::sys::main_async;

#[derive(Default)]
pub struct SubSync {
    /// Bumped for every new file, so late results for an old one are dropped.
    generation: u64,
    /// Speech scores of the current file, once analysed.
    speech: Option<Arc<Vec<f32>>>,
    /// External files already synced (or tried) for the current file.
    seen: HashSet<String>,
    busy: bool,
    queued: Vec<Job>,
}

#[derive(Clone)]
struct Job {
    track: i64,
    file: String,
    manual: bool,
}

enum Outcome {
    Synced { fit: Fit, path: PathBuf },
    InSync,
    NoMatch,
    Failed(String),
}

struct Track {
    id: i64,
    file: String,
    title: String,
    lang: String,
}

impl Controller {
    fn subsync_dir(&self) -> PathBuf {
        self.paths.data_dir.join("cache").join("subsync")
    }

    fn external_sub_tracks(&self) -> Vec<Track> {
        let count = self.mpv.get_i64("track-list/count").unwrap_or(0);
        (0..count)
            .filter_map(|i| {
                let p = |f: &str| format!("track-list/{i}/{f}");
                if self.mpv.get_string(&p("type")).as_deref() != Some("sub")
                    || !self.mpv.get_bool(&p("external")).unwrap_or(false)
                {
                    return None;
                }
                Some(Track {
                    id: self.mpv.get_i64(&p("id"))?,
                    file: self.mpv.get_string(&p("external-filename"))?,
                    title: self.mpv.get_string(&p("title")).unwrap_or_default(),
                    lang: self.mpv.get_string(&p("lang")).unwrap_or_default(),
                })
            })
            .collect()
    }

    /// The file being played, if it is a local file.
    fn local_media(&self) -> Option<String> {
        let path = self.mpv.get_string("path")?;
        let path = path.strip_prefix("file://").unwrap_or(&path).to_owned();
        Path::new(&path).is_file().then_some(path)
    }

    pub(super) fn subsync_new_file(&self) {
        let mut s = self.subsync.borrow_mut();
        s.generation += 1;
        s.speech = None;
        s.seen.clear();
        s.queued.clear();
    }

    /// Called when the track list changes: queues external subtitles not seen yet.
    pub(super) fn auto_sync_subtitles(&self) {
        if !self.settings.borrow().sub_sync || self.local_media().is_none() {
            return;
        }
        let ours = self.subsync_dir();
        let jobs: Vec<Job> = {
            let s = self.subsync.borrow();
            self.external_sub_tracks()
                .into_iter()
                .filter(|t| !s.seen.contains(&t.file) && !Path::new(&t.file).starts_with(&ours))
                .filter(|t| subsync::is_supported(Path::new(&t.file)) && Path::new(&t.file).is_file())
                .map(|t| Job { track: t.id, file: t.file, manual: false })
                .collect()
        };
        for job in jobs {
            self.queue_sync(job);
        }
    }

    /// "Sync to Audio Now": the selected subtitle, primary first.
    pub(super) fn sync_subtitles_now(&self) {
        let tracks = self.external_sub_tracks();
        let selected = ["sid", "secondary-sid"]
            .iter()
            .filter_map(|p| self.mpv.get_string(p).and_then(|v| v.parse::<i64>().ok()))
            .find_map(|id| tracks.iter().find(|t| t.id == id));
        let Some(track) = selected.filter(|t| subsync::is_supported(Path::new(&t.file))) else {
            self.show_toast(tr(T::SyncUnsupported), 3.0);
            return;
        };
        if self.local_media().is_none() {
            self.show_toast(tr(T::SyncFailed), 3.0);
            return;
        }
        // A synced copy is aligned again from its own timestamps, which is harmless.
        self.queue_sync(Job { track: track.id, file: track.file.clone(), manual: true });
        self.show_toast(tr(T::SyncingSubtitles), 10.0);
    }

    fn queue_sync(&self, job: Job) {
        {
            let mut s = self.subsync.borrow_mut();
            s.seen.insert(job.file.clone());
            if s.busy {
                s.queued.push(job);
                return;
            }
            s.busy = true;
        }
        self.run_sync(job);
    }

    fn run_sync(&self, job: Job) {
        let Some(media) = self.local_media() else {
            self.subsync.borrow_mut().busy = false;
            return;
        };
        let (generation, speech) = {
            let s = self.subsync.borrow();
            (s.generation, s.speech.clone())
        };
        // Decode the track that is playing, unless it comes from another file.
        let aid = (!self.mpv.get_bool("current-tracks/audio/external").unwrap_or(false))
            .then(|| self.mpv.get_i64("current-tracks/audio/id"))
            .flatten();
        let dir = self.subsync_dir();
        std::thread::spawn(move || {
            let speech = match speech {
                Some(s) => Ok(s),
                None => {
                    let scratch = std::env::temp_dir().join(format!("vega-subsync-{}.pcm", std::process::id()));
                    subsync::analyze_audio(&media, aid, &scratch).map(Arc::new)
                }
            };
            let outcome = match &speech {
                Ok(speech) => sync_one(speech, &job.file, &dir),
                Err(e) => Outcome::Failed(e.clone()),
            };
            main_async(move || crate::ui::with_controller(|c| c.sync_finished(generation, speech.ok(), job, outcome)));
        });
    }

    fn sync_finished(&self, generation: u64, speech: Option<Arc<Vec<f32>>>, job: Job, outcome: Outcome) {
        let next = {
            let mut s = self.subsync.borrow_mut();
            if s.generation != generation {
                s.busy = false;
                return;
            }
            if s.speech.is_none() {
                s.speech = speech;
            }
            let next = (!s.queued.is_empty()).then(|| s.queued.remove(0));
            s.busy = next.is_some();
            next
        };
        match outcome {
            Outcome::Synced { fit, path } => {
                self.replace_track(job.track, &path);
                let mut text = format!("{:+.2} s", fit.offset).replace('-', "−");
                if let Some(label) = fit.ratio_label() {
                    text.push_str(&format!(" · {label}"));
                }
                self.show_toast(&trf(T::SubtitlesSynced, &text), 3.0);
            }
            Outcome::InSync if job.manual => self.show_toast(tr(T::SubtitlesInSync), 2.5),
            Outcome::NoMatch if job.manual => self.show_toast(tr(T::SyncFailed), 3.0),
            Outcome::Failed(e) => {
                eprintln!("vega: subtitle sync: {e}");
                if job.manual {
                    self.show_toast(tr(T::SyncFailed), 3.0);
                }
            }
            _ => {}
        }
        if let Some(job) = next {
            self.run_sync(job);
        }
    }

    /// Loads `path` in place of track `old`, in the same slot, with the same title and language.
    fn replace_track(&self, old: i64, path: &Path) {
        let Some(track) = self.external_sub_tracks().into_iter().find(|t| t.id == old) else { return };
        let selected = |p: &str| self.mpv.get_string(p).and_then(|v| v.parse::<i64>().ok()) == Some(old);
        let (primary, secondary) = (selected("sid"), selected("secondary-sid"));
        let path = path.to_string_lossy();
        let flag = if primary { "select" } else { "auto" };
        if let Err(e) = self.mpv.command(&["sub-add", &path, flag, &track.title, &track.lang]) {
            eprintln!("vega: {e}");
            return;
        }
        if secondary {
            if let Some(new) = self.external_sub_tracks().into_iter().rev().find(|t| t.file == path) {
                self.mpv.set_string("secondary-sid", &new.id.to_string());
            }
        }
        self.command(&["sub-remove", &old.to_string()]);
    }
}

fn sync_one(speech: &[f32], file: &str, dir: &Path) -> Outcome {
    let raw = match std::fs::read(file) {
        Ok(r) => r,
        Err(e) => return Outcome::Failed(format!("{file}: {e}")),
    };
    match subsync::sync_file(speech, &raw) {
        None => Outcome::Failed(format!("{file}: no timestamps")),
        Some(Err(fit)) => {
            eprintln!("vega: subtitle sync: no confident match for {file} ({fit:?})");
            Outcome::NoMatch
        }
        Some(Ok((fit, _))) if fit.is_identity() => Outcome::InSync,
        Some(Ok((fit, bytes))) => {
            let path = dir.join(synced_name(Path::new(file)));
            let written = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, bytes));
            match written {
                Ok(()) => Outcome::Synced { fit, path },
                Err(e) => Outcome::Failed(format!("{}: {e}", path.display())),
            }
        }
    }
}

/// "ep1.ja.ass" → "ep1.ja.synced.ass"; a synced copy keeps its name.
fn synced_name(file: &Path) -> String {
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "subtitle".into());
    let ext = file.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "srt".into());
    let stem = stem.strip_suffix(".synced").unwrap_or(&stem);
    format!("{stem}.synced.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synced_names() {
        assert_eq!(synced_name(Path::new("/c/1-2-Show.jp.ass")), "1-2-Show.jp.synced.ass");
        assert_eq!(synced_name(Path::new("/c/x.synced.srt")), "x.synced.srt");
    }
}
