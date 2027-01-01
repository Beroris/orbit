//! The timer and the stopwatch. Both keep going with the launcher closed, and neither ticks in the
//! background: a running timer sets one Windows timer for the moment it ends, and the launcher
//! redraws once a second only while it's showing one of them. Times are taken from the wall clock,
//! so a timer still ends at the right moment after the PC has been asleep.

use std::io::Read;
use std::path::Path;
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
        let seconds = seconds.min(MOST.saturating_sub(self.length));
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

    /// Keeps the running or paused timer in the data folder, so it's still there after a restart and
    /// the user's other programs can show it. Takes it away once there's none.
    pub fn save(dir: &Path, timer: Option<&Countdown>) {
        let path = dir.join(TIMER_FILE);
        let Some(timer) = timer.filter(|timer| !timer.done && timer.length > 0) else {
            Self::forget(dir);
            return;
        };
        let ends_ms = timer.ends.and_then(|ends| ends.duration_since(UNIX_EPOCH).ok()).map_or(0, |since| since.as_millis() as u64);
        let json = serde_json::json!({
            "label": "Timer",
            "total_secs": timer.length,
            "ends_at_unix_ms": ends_ms,
            "paused": timer.ends.is_none(),
            "remaining_secs": timer.shown_seconds(),
        });
        let _ = patiently(|| crate::util::write_atomic(&path, json.to_string().as_bytes()));
    }

    /// Takes the kept timer away. False if there was none, or it can't be.
    pub fn forget(dir: &Path) -> bool {
        patiently(|| std::fs::remove_file(dir.join(TIMER_FILE))).is_ok()
    }

    /// The timer that was kept when Orbit last closed. A file that can't be right is forgotten. One
    /// that has ended isn't, until it's been said.
    pub fn load(dir: &Path) -> Option<Kept> {
        // Orbit writes about 100 bytes. Of a file that isn't its own, no more than this is read.
        const LARGEST: u64 = 4096;
        let mut raw = Vec::new();
        std::fs::File::open(dir.join(TIMER_FILE)).ok()?.take(LARGEST + 1).read_to_end(&mut raw).ok()?;
        let kept = std::str::from_utf8(&raw).ok().filter(|raw| raw.len() as u64 <= LARGEST).and_then(Self::parse);
        if kept.is_none() {
            Self::forget(dir);
        }
        kept
    }

    fn parse(raw: &str) -> Option<Kept> {
        let kept: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
        let length = kept.get("total_secs")?.as_u64()?;
        let ends_ms = kept.get("ends_at_unix_ms")?.as_u64()?;
        let paused = kept.get("paused")?.as_bool()?;
        let left = kept.get("remaining_secs")?.as_u64()?;
        if length == 0 || length > MOST || if paused { left == 0 } else { ends_ms == 0 } {
            return None;
        }
        // Never more left than the whole timer, such as after the PC's clock was set back.
        let whole = Duration::from_secs(length);
        if paused {
            return Some(Kept::Going(Countdown { length, ends: None, left: Duration::from_secs(left).min(whole), done: false }));
        }
        let now = now();
        let ends = UNIX_EPOCH.checked_add(Duration::from_millis(ends_ms))?;
        let left = ends.duration_since(now).unwrap_or_default().min(whole);
        if left.is_zero() {
            return Some(Kept::Ended { length, at: (ends_ms / 1000) as i64 });
        }
        Some(Kept::Going(Countdown { length, ends: Some(now + left), left, done: false }))
    }
}

/// Tries a few times, for some 40 ms at most: another program may be reading the file just then.
fn patiently(mut change: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    for _ in 0..4 {
        match change() {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(10)),
            done => return done,
        }
    }
    change()
}

/// The timer's file in the data folder.
pub const TIMER_FILE: &str = "timer.json";

/// The longest a timer can get to with time added, in seconds. A kept one that says it's longer is
/// from a damaged file.
const MOST: u64 = 30 * 24 * 3600;

/// What became of a timer while Orbit was closed.
#[derive(Clone, Debug)]
pub enum Kept {
    /// It's still running, or still paused.
    Going(Countdown),
    /// It ran out at `at`, in Unix seconds. This is said once.
    Ended { length: u64, at: i64 },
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

    /// A data folder of a test's own, gone when the test is.
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("orbit-timer-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn keep(&self, length: u64, ends_ms: u64, paused: bool, left: u64) {
            let json = serde_json::json!({ "label": "Timer", "total_secs": length, "ends_at_unix_ms": ends_ms, "paused": paused, "remaining_secs": left });
            std::fs::write(self.0.join(TIMER_FILE), json.to_string()).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn going(dir: &Path) -> Countdown {
        match Countdown::load(dir) {
            Some(Kept::Going(timer)) => timer,
            other => panic!("not going: {other:?}"),
        }
    }

    fn ms_from_now(seconds: i64) -> u64 {
        (now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64 + seconds * 1000) as u64
    }

    #[test]
    fn a_timer_is_kept_across_a_restart() {
        let folder = Folder::new("restart");
        let mut timer = Countdown::start(120);
        Countdown::save(&folder.0, Some(&timer));
        let kept = going(&folder.0);
        assert!(kept.running() && kept.length == 120 && (118..=120).contains(&kept.shown_seconds()));
        timer.pause();
        Countdown::save(&folder.0, Some(&timer));
        let kept = going(&folder.0);
        assert!(!kept.running() && (118..=120).contains(&kept.shown_seconds()));
        Countdown::save(&folder.0, None);
        assert!(!folder.0.join(TIMER_FILE).exists());
        assert!(Countdown::load(&folder.0).is_none());
    }

    #[test]
    fn each_data_folder_has_a_timer_of_its_own() {
        let (mine, other) = (Folder::new("mine"), Folder::new("other"));
        Countdown::save(&mine.0, Some(&Countdown::start(120)));
        assert!(Countdown::load(&other.0).is_none());
        Countdown::save(&other.0, None);
        assert_eq!(going(&mine.0).length, 120);
    }

    #[test]
    fn a_timer_that_ran_out_while_orbit_was_closed_is_said_once() {
        let folder = Folder::new("ended");
        let ended = ms_from_now(-90);
        folder.keep(300, ended, false, 300);
        match Countdown::load(&folder.0) {
            Some(Kept::Ended { length: 300, at }) => assert_eq!(at, (ended / 1000) as i64),
            other => panic!("not ended: {other:?}"),
        }
        assert!(Countdown::forget(&folder.0) && !Countdown::forget(&folder.0));
        assert!(Countdown::load(&folder.0).is_none());
    }

    #[test]
    fn a_timer_is_forgotten_even_while_another_program_reads_it() {
        use std::os::windows::fs::OpenOptionsExt;
        const SHARE_READ_ONLY: u32 = 1;
        let folder = Folder::new("read");
        Countdown::save(&folder.0, Some(&Countdown::start(120)));
        let reader = std::fs::OpenOptions::new().read(true).share_mode(SHARE_READ_ONLY).open(folder.0.join(TIMER_FILE)).unwrap();
        assert!(std::fs::remove_file(folder.0.join(TIMER_FILE)).is_err());
        let reading = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            drop(reader);
        });
        Countdown::save(&folder.0, None);
        reading.join().unwrap();
        assert!(!folder.0.join(TIMER_FILE).exists());
    }

    #[test]
    fn a_damaged_timer_file_never_stops_orbit() {
        let folder = Folder::new("damaged");
        for (length, ends, paused, left) in [
            (60, u64::MAX, false, 60),
            (u64::MAX, ms_from_now(60), false, 60),
            (u64::MAX, 0, true, u64::MAX),
            (60, 0, true, u64::MAX),
            (60, 0, true, 0),
            (0, 0, false, 0),
            (0, ms_from_now(60), false, 60),
        ] {
            folder.keep(length, ends, paused, left);
            if let Some(Kept::Going(mut timer)) = Countdown::load(&folder.0) {
                timer.resume();
                assert!(timer.remaining() <= Duration::from_secs(60), "{timer:?}");
                timer.add(60);
            }
        }
        let fine = r#"{"total_secs":60,"ends_at_unix_ms":0,"paused":true,"remaining_secs":60}"#;
        let too_long = format!("{fine}{}", " ".repeat(5000));
        for bytes in [&b""[..], b"{", b"[]", b"{\"total_secs\":\"x\"}", b"null", b"\xff\xfe\x00", too_long.as_bytes()] {
            std::fs::write(folder.0.join(TIMER_FILE), bytes).unwrap();
            assert!(Countdown::load(&folder.0).is_none());
            assert!(!folder.0.join(TIMER_FILE).exists());
        }
        std::fs::write(folder.0.join(TIMER_FILE), fine).unwrap();
        assert_eq!(going(&folder.0).length, 60);
    }

    #[test]
    fn time_can_only_be_added_up_to_a_limit() {
        let mut timer = Countdown::start(60);
        timer.add(u64::MAX);
        assert_eq!(timer.length, MOST);
        assert!(timer.remaining() <= Duration::from_secs(MOST));
    }
}
