//! The timer and the stopwatch. Both keep going with the launcher closed, and neither ticks in the
//! background: a running timer sets one Windows timer for the moment it ends, and the launcher
//! redraws once a second only while it's showing one of them. Times are taken from the wall clock,
//! so a timer still ends at the right moment after the PC has been asleep.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn now() -> SystemTime {
    SystemTime::now()
}

/// A timer counting down.
#[derive(Clone, Debug)]
pub struct Countdown {
    /// How long it was set for, in seconds, plus any time added.
    pub length: u64,
    /// When it ends, while it runs.
    ends: Option<SystemTime>,
    /// What was left when it was paused.
    left: Duration,
    pub done: bool,
}

impl Countdown {
    pub fn start(seconds: u64) -> Countdown {
        let length = Duration::from_secs(seconds);
        Countdown { length: seconds, ends: Some(now() + length), left: length, done: false }
    }

    /// A timer `length` seconds long with `left` of them still to go, for previews.
    pub fn with_left(length: u64, left: u64) -> Countdown {
        Countdown { length, ends: Some(now() + Duration::from_secs(left)), left: Duration::from_secs(left), done: false }
    }

    pub fn running(&self) -> bool {
        self.ends.is_some()
    }

    pub fn remaining(&self) -> Duration {
        match self.ends {
            Some(ends) => ends.duration_since(now()).unwrap_or(Duration::ZERO),
            None if self.done => Duration::ZERO,
            None => self.left,
        }
    }

    /// The seconds a clock shows: rounded up, so it reads 0:00 only once it has ended.
    pub fn shown_seconds(&self) -> u64 {
        let left = self.remaining();
        left.as_secs() + u64::from(left.subsec_nanos() > 0)
    }

    /// How much is left, from 1 when it starts to 0 when it ends.
    pub fn fraction_left(&self) -> f32 {
        if self.length == 0 { 0.0 } else { (self.remaining().as_secs_f32() / self.length as f32).clamp(0.0, 1.0) }
    }

    pub fn pause(&mut self) {
        if self.ends.is_some() {
            self.left = self.remaining();
            self.ends = None;
        }
    }

    pub fn resume(&mut self) {
        if self.ends.is_none() && !self.done {
            self.ends = Some(now() + self.left);
        }
    }

    pub fn add(&mut self, seconds: u64) {
        let more = Duration::from_secs(seconds);
        self.length += seconds;
        if self.done {
            self.done = false;
            self.ends = Some(now() + more);
        } else if let Some(ends) = self.ends {
            self.ends = Some(ends + more);
        } else {
            self.left += more;
        }
    }

    /// Marks it ended, if its time is up. True the once it ends.
    pub fn check_done(&mut self) -> bool {
        if self.running() && self.remaining().is_zero() {
            self.ends = None;
            self.done = true;
            return true;
        }
        false
    }

    /// Where the shared timer file lives for this user (`%LOCALAPPDATA%\Orbit\timer.json`, or `ORBIT_DATA` for tests).
    fn shared_path() -> Option<PathBuf> {
        let dir = std::env::var_os("ORBIT_DATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Orbit")))?;
        Some(dir.join("timer.json"))
    }

    /// Share the running or paused timer with other apps of the same user, and remove it when cleared or done.
    pub fn save(timer: Option<&Countdown>) {
        let Some(path) = Self::shared_path() else { return };
        let Some(t) = timer.filter(|t| !t.done && t.length > 0) else {
            let _ = std::fs::remove_file(&path);
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let ends_ms = t
            .ends
            .and_then(|e| e.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        let paused = t.ends.is_none();
        let remaining_secs = t.shown_seconds();
        let json = format!(
            "{{\"label\":\"Timer\",\"total_secs\":{},\"ends_at_unix_ms\":{},\"paused\":{},\"remaining_secs\":{}}}",
            t.length, ends_ms, paused, remaining_secs
        );
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    /// Restore an active or paused timer saved before Orbit restarted.
    pub fn load() -> Option<Countdown> {
        let path = Self::shared_path()?;
        let raw = std::fs::read_to_string(&path).ok()?;
        let val: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
        let length = val.get("total_secs")?.as_u64()?;
        let ends_ms = val.get("ends_at_unix_ms")?.as_u64().unwrap_or(0);
        let paused = val.get("paused")?.as_bool().unwrap_or(false);
        let remaining_secs = val.get("remaining_secs")?.as_u64().unwrap_or(0);
        if length == 0 {
            return None;
        }
        if paused {
            if remaining_secs == 0 {
                let _ = std::fs::remove_file(&path);
                return None;
            }
            return Some(Countdown { length, ends: None, left: Duration::from_secs(remaining_secs), done: false });
        }
        let ends = UNIX_EPOCH.checked_add(Duration::from_millis(ends_ms))?;
        if ends <= now() {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        let left = ends.duration_since(now()).unwrap_or(Duration::ZERO);
        Some(Countdown { length, ends: Some(ends), left, done: false })
    }
}

/// A stopwatch counting up.
#[derive(Clone, Debug, Default)]
pub struct Stopwatch {
    started: Option<SystemTime>,
    banked: Duration,
}

impl Stopwatch {
    pub fn running(&self) -> bool {
        self.started.is_some()
    }

    pub fn elapsed(&self) -> Duration {
        self.banked + self.started.map_or(Duration::ZERO, |started| now().duration_since(started).unwrap_or(Duration::ZERO))
    }

    /// A stopwatch that has been running for `seconds`, for previews.
    pub fn from_elapsed(seconds: u64) -> Stopwatch {
        Stopwatch { started: Some(now()), banked: Duration::from_secs(seconds) }
    }

    pub fn is_reset(&self) -> bool {
        !self.running() && self.banked.is_zero()
    }

    pub fn start(&mut self) {
        if self.started.is_none() {
            self.started = Some(now());
        }
    }

    pub fn pause(&mut self) {
        if self.started.is_some() {
            self.banked = self.elapsed();
            self.started = None;
        }
    }

    pub fn reset(&mut self) {
        *self = Stopwatch::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_pauses_resumes_and_takes_more_time() {
        let mut timer = Countdown::start(60);
        assert!(timer.running());
        assert!(timer.shown_seconds() <= 60 && timer.shown_seconds() >= 59);
        timer.pause();
        assert!(!timer.running());
        let left = timer.remaining();
        timer.add(60);
        assert_eq!(timer.remaining(), left + Duration::from_secs(60));
        assert_eq!(timer.length, 120);
        timer.resume();
        assert!(timer.running());
        assert!(!timer.check_done());
    }

    #[test]
    fn a_finished_timer_says_so_once() {
        let mut timer = Countdown { length: 1, ends: Some(now() - Duration::from_secs(1)), left: Duration::ZERO, done: false };
        assert!(timer.check_done());
        assert!(timer.done && !timer.running());
        assert!(!timer.check_done());
        assert_eq!(timer.shown_seconds(), 0);
        timer.add(30);
        assert!(timer.running() && !timer.done);
    }

    #[test]
    fn a_stopwatch_keeps_its_time_while_paused() {
        let mut watch = Stopwatch::default();
        assert!(watch.is_reset());
        watch.start();
        watch.pause();
        let held = watch.elapsed();
        assert_eq!(watch.elapsed(), held);
        watch.reset();
        assert!(watch.is_reset());
    }

    #[test]
    fn a_timer_saves_and_restores_across_restart() {
        let dir = std::env::temp_dir().join(format!("orbit-orb68-{}", std::process::id()));
        unsafe { std::env::set_var("ORBIT_DATA", &dir) };
        let mut t = Countdown::start(120);
        Countdown::save(Some(&t));
        let loaded = Countdown::load().expect("should restore running timer");
        assert_eq!(loaded.length, 120);
        assert!(loaded.running());
        assert!(loaded.shown_seconds() >= 118 && loaded.shown_seconds() <= 120);

        t.pause();
        Countdown::save(Some(&t));
        let paused = Countdown::load().expect("should restore paused timer");
        assert!(!paused.running());
        assert!(paused.shown_seconds() >= 118);

        // A damaged file must not stop Orbit from opening.
        let bad = r#"{"total_secs":60,"ends_at_unix_ms":18446744073709551615,"paused":false,"remaining_secs":60}"#;
        std::fs::write(dir.join("timer.json"), bad).unwrap();
        assert!(Countdown::load().is_none());

        Countdown::save(None);
        assert!(Countdown::load().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
