//! What's playing, as Windows knows it: the same title, artist and picture its own media flyout
//! shows, from whichever app last played something. A thread of its own listens for Windows
//! saying it changed, only while the launcher is open with the Now Playing card on it, and
//! nothing is kept on disk or sent anywhere. Play, pause, next and previous go to that app the
//! same way.

use crate::util::SendHwnd;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

/// The largest cover that's read. A cover is a few hundred kilobytes at most.
const ART_LIMIT: u64 = 8 * 1024 * 1024;
/// How long an app is given to act on play or pause. Until it does, or this long has passed, what
/// it says isn't shown: the button has already changed, and mustn't change back and forth.
const SETTLE: Duration = Duration::from_millis(1500);
/// How often it's asked again while it's given that time.
const SETTLE_EVERY: Duration = Duration::from_millis(60);
/// Windows says when something changes. In case it doesn't, it's asked this often anyway.
const ASK_EVERY: Duration = Duration::from_millis(2000);

/// What's playing, or paused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playing {
    pub title: String,
    pub artist: String,
    /// The app it's playing in, such as "Spotify".
    pub app: String,
    pub playing: bool,
    pub can_next: bool,
    pub can_previous: bool,
}

impl Playing {
    /// What tells one track from another, for knowing when its cover needs reading again.
    fn key(&self) -> String {
        format!("{}\n{}\n{}", self.title, self.artist, self.app)
    }
}

/// A cover, cut square and scaled: `size` pixels each way, premultiplied BGRA.
pub struct Art {
    pub size: i32,
    pub pixels: Vec<u8>,
}

/// Something to tell the app that's playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Toggle,
    Next,
    Previous,
}

/// What the window's thread asks of the one that listens.
enum Ask {
    /// Read what's playing now.
    Look,
    /// Windows said the track, or something about it such as its cover, changed.
    Changed,
    /// Pass a command on. The number counts the commands so far.
    Do(Command, u64),
    Stop,
}

/// What a look found, handed from its thread to the window's.
struct Answer {
    /// The commands that had been passed on when this was read.
    commands: u64,
    playing: Option<Playing>,
    /// The cover, when it was read again: which track it's for, and the picture if it has one.
    art: Option<(String, Option<Art>)>,
}

static DONE: Mutex<Option<Answer>> = Mutex::new(None);

/// Which listener's news counts: the newest one's. One that was told to stop may still be
/// reading a cover, and what it then has to say is old.
static LIVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Default)]
pub struct Media {
    pub now: Option<Playing>,
    pub art: Option<Art>,
    /// The track `art` was read for, whether or not it had a cover.
    art_of: String,
    /// The thread that listens, while there is one, and the cover size it reads.
    listener: Option<(Sender<Ask>, i32)>,
    /// How many commands have been passed on.
    commands: u64,
}

impl Media {
    /// Starts listening for what's playing, if that hasn't started, and passes on `command` if
    /// there is one. News comes as `message`, at once and then whenever something changes. True
    /// if what's shown changed here and now: play and pause change their button before the app
    /// answers, so a press shows at once.
    pub fn ask(&mut self, command: Option<Command>, art_size: i32, main: SendHwnd, message: u32) -> bool {
        if self.listener.as_ref().is_none_or(|(_, size)| *size != art_size) {
            self.stop();
            let (to, from) = channel();
            let own = to.clone();
            // It counts on from here: what it reads is as new as every command so far.
            let seen = self.commands;
            let live = LIVE.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            let started = std::thread::Builder::new().name("orbit-media".into()).stack_size(256 * 1024).spawn(move || listen(from, own, art_size, seen, live, main, message));
            if started.is_ok() {
                self.listener = Some((to, art_size));
            }
        }
        let Some((to, _)) = &self.listener else { return false };
        let Some(command) = command else {
            // A listener that has ended is started again the next time.
            if to.send(Ask::Look).is_err() {
                self.listener = None;
            }
            return false;
        };
        self.commands += 1;
        if to.send(Ask::Do(command, self.commands)).is_err() {
            self.listener = None;
            return false;
        }
        match (&mut self.now, command) {
            (Some(playing), Command::Toggle) => {
                playing.playing = !playing.playing;
                true
            }
            _ => false,
        }
    }

    /// Stops listening: the launcher has gone, or the card has. What was last heard is kept, so
    /// the card isn't blank when the launcher next opens.
    pub fn stop(&mut self) {
        if let Some((to, _)) = self.listener.take() {
            LIVE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = to.send(Ask::Stop);
        }
    }

    /// News arrived. True if what's shown changed.
    pub fn arrived(&mut self) -> bool {
        let Some(answer) = DONE.lock().ok().and_then(|mut done| done.take()) else { return false };
        // A cover is its track's whichever press it was read before, and the listener won't read
        // it a second time, so it's kept either way.
        let mut changed = false;
        if let Some((of, art)) = answer.art {
            self.art_of = of;
            self.art = art;
            changed = true;
        }
        // Read before the newest command was passed on: what that command did is still to come.
        if answer.commands < self.commands {
            return changed;
        }
        changed |= self.now != answer.playing;
        self.now = answer.playing;
        if self.now.is_none() && self.art.is_some() {
            self.art = None;
            self.art_of.clear();
            changed = true;
        }
        changed
    }

    /// The card left the row: nothing is kept.
    pub fn forget(&mut self) {
        self.stop();
        *self = Media { commands: self.commands, ..Media::default() };
    }

    /// For a preview: something made up, never the real session.
    pub fn pretend(&mut self, playing: Option<Playing>, art: Option<Art>) {
        self.art_of = playing.as_ref().map(Playing::key).unwrap_or_default();
        self.now = playing;
        self.art = art;
    }

    /// The cover to show: the one read for the track that's showing, and no other's.
    pub fn cover(&self) -> Option<&Art> {
        self.art.as_ref().filter(|_| self.now.as_ref().is_some_and(|now| now.key() == self.art_of))
    }
}

/// The session being listened to, and how to stop.
struct Heard {
    session: Session,
    properties: i64,
    playback: i64,
}

impl Drop for Heard {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.properties);
        let _ = self.session.RemovePlaybackInfoChanged(self.playback);
    }
}

/// Listens until told to stop: reads what's playing whenever Windows says it changed, passes
/// commands on, and tells the window each time there's something new to show.
fn listen(from: Receiver<Ask>, own: Sender<Ask>, art_size: i32, seen: u64, live: u64, main: SendHwnd, message: u32) {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    if let Some(manager) = Manager::RequestAsync().ok().and_then(|asked| asked.join().ok()) {
        let tell = |own: &Sender<Ask>, track: bool| {
            let own = own.clone();
            move || {
                let _ = own.send(if track { Ask::Changed } else { Ask::Look });
            }
        };
        let changed = tell(&own, true);
        let sessions = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
            changed();
            Ok(())
        }));
        let mut heard: Option<Heard> = None;
        // The track the window has the cover of, the commands passed on, and play or pause that's
        // waiting for its app: until when, and whether it was playing before.
        let (mut held, mut commands, mut settling) = (String::new(), seen, None::<(Instant, bool)>);
        // Whether the cover is to be read again, though the track is the one it was.
        let mut fresh = false;
        let mut next = Some(Ask::Look);
        'listening: loop {
            let ask = match next.take() {
                Some(ask) => ask,
                None => match from.recv_timeout(if settling.is_some() { SETTLE_EVERY } else { ASK_EVERY }) {
                    Ok(ask) => ask,
                    Err(RecvTimeoutError::Timeout) => Ask::Look,
                    Err(RecvTimeoutError::Disconnected) => break,
                },
            };
            let session = manager.GetCurrentSession().ok();
            match ask {
                Ask::Stop => break,
                Ask::Do(command, number) => {
                    commands = number;
                    if let Some(session) = &session {
                        let before = session.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()).is_ok_and(|status| status == Status::Playing);
                        let sent = match command {
                            Command::Toggle => session.TryTogglePlayPauseAsync(),
                            Command::Next => session.TrySkipNextAsync(),
                            Command::Previous => session.TrySkipPreviousAsync(),
                        };
                        let taken = sent.and_then(|sent| sent.join()).unwrap_or(false);
                        settling = (taken && command == Command::Toggle).then(|| (Instant::now() + SETTLE, before));
                    }
                }
                Ask::Look => {}
                Ask::Changed => fresh = true,
            }
            // Several changes at once, as when a track ends, are one look.
            loop {
                match from.try_recv() {
                    Ok(Ask::Look) => {}
                    Ok(Ask::Changed) => fresh = true,
                    Ok(Ask::Stop) => break 'listening,
                    Ok(other) => {
                        next = Some(other);
                        break;
                    }
                    Err(_) => break,
                }
            }
            // Listen to the session that's current now, which may be another app's than before.
            if heard.as_ref().map(|heard| &heard.session) != session.as_ref() {
                heard = session.as_ref().and_then(|session| {
                    let (properties, playback) = (tell(&own, true), tell(&own, false));
                    let properties = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                        properties();
                        Ok(())
                    }));
                    let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                        playback();
                        Ok(())
                    }));
                    Some(Heard { session: session.clone(), properties: properties.ok()?, playback: playback.ok()? })
                });
            }
            let read = session.as_ref().and_then(read);
            if let Some((until, before)) = settling {
                if read.as_ref().is_some_and(|(playing, _)| playing.playing == before) && Instant::now() < until {
                    continue;
                }
                settling = None;
            }
            let answer = match read {
                Some((playing, properties)) => {
                    let key = playing.key();
                    // A cover can arrive after its title, so it's read again whenever Windows
                    // said the track changed. Play and pause leave it be: reading and scaling a
                    // picture would only keep the next press waiting.
                    let art = (fresh || key != held).then(|| (key.clone(), properties.Thumbnail().ok().and_then(|picture| read_art(&picture, art_size))));
                    fresh = false;
                    held = key;
                    Answer { commands, playing: Some(playing), art }
                }
                None => {
                    held.clear();
                    Answer { commands, playing: None, art: None }
                }
            };
            // Told to stop, it has nothing more to say, but it goes on to whatever it was asked
            // before that: a pause the card already shows isn't lost with the launcher.
            if publish(answer, live) {
                main.post(message, 0, 0);
            }
        }
        drop(heard);
        if let Ok(token) = sessions {
            let _ = manager.RemoveCurrentSessionChanged(token);
        }
    }
    if initialized {
        unsafe { CoUninitialize() };
    }
}

/// Leaves an answer for the window, unless this listener is no longer the one listening, which
/// it's told by getting false back. An answer the window hasn't taken yet is replaced, but a cover
/// read for it isn't lost when the newer answer brings none.
fn publish(mut answer: Answer, live: u64) -> bool {
    if let Ok(mut done) = DONE.lock() {
        if LIVE.load(std::sync::atomic::Ordering::SeqCst) != live {
            return false;
        }
        if answer.art.is_none()
            && let Some(Answer { art: Some((of, art)), .. }) = done.take()
            && answer.playing.as_ref().is_some_and(|playing| playing.key() == of)
        {
            answer.art = Some((of, art));
        }
        *done = Some(answer);
    }
    true
}

fn read(session: &Session) -> Option<(Playing, windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties)> {
    let properties = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = properties.Title().ok()?.to_string();
    if title.trim().is_empty() {
        return None;
    }
    let artist = properties.Artist().map(|artist| artist.to_string()).unwrap_or_default();
    let info = session.GetPlaybackInfo().ok()?;
    let playing = info.PlaybackStatus().is_ok_and(|status| status == Status::Playing);
    let controls = info.Controls().ok();
    let can = |ask: fn(&windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackControls) -> windows::core::Result<bool>| controls.as_ref().is_some_and(|controls| ask(controls).unwrap_or(false));
    let app = app_name(&session.SourceAppUserModelId().map(|id| id.to_string()).unwrap_or_default());
    Some((Playing { title, artist, app, playing, can_next: can(|c| c.IsNextEnabled()), can_previous: can(|c| c.IsPreviousEnabled()) }, properties))
}

/// A name to show for the app Windows says is playing: "Spotify" from "Spotify.exe" or from
/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify". Nothing, when it's only an id.
pub fn app_name(id: &str) -> String {
    let name = id.rsplit('!').next().unwrap_or(id).rsplit(['\\', '/']).next().unwrap_or(id);
    let name = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name);
    let known = match name.to_ascii_lowercase().as_str() {
        "chrome" => "Chrome",
        "msedge" => "Edge",
        "firefox" => "Firefox",
        "app" | "" => return String::new(),
        _ => name,
    };
    // An id such as "308046B0AF4A39CB" or "{6D809377-...}" says nothing to anyone.
    if known.len() > 24 || known.contains(['{', '_', '.']) || known.chars().filter(char::is_ascii_digit).count() > 3 {
        return String::new();
    }
    let mut letters = known.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn read_art(picture: &windows::Storage::Streams::IRandomAccessStreamReference, size: i32) -> Option<Art> {
    use windows::Storage::Streams::DataReader;
    let stream = picture.OpenReadAsync().ok()?.join().ok()?;
    let length = stream.Size().ok()?;
    if length == 0 || length > ART_LIMIT {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    reader.LoadAsync(length as u32).ok()?.join().ok()?;
    let mut bytes = vec![0u8; length as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    square(&bytes, size)
}

/// The middle of a picture, as a square `size` pixels each way.
pub fn square(bytes: &[u8], size: i32) -> Option<Art> {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    if size <= 0 {
        return None;
    }
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame).ok()?;
        let (mut width, mut height) = (0u32, 0u32);
        source.GetSize(&mut width, &mut height).ok()?;
        let side = width.min(height);
        if side == 0 {
            return None;
        }
        let middle = WICRect { X: ((width - side) / 2) as i32, Y: ((height - side) / 2) as i32, Width: side as i32, Height: side as i32 };
        let clipper = factory.CreateBitmapClipper().ok()?;
        clipper.Initialize(&source, &middle).ok()?;
        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler.Initialize(&clipper, size as u32, size as u32, WICBitmapInterpolationModeFant).ok()?;
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        scaler.CopyPixels(std::ptr::null(), (size * 4) as u32, &mut pixels).ok()?;
        Some(Art { size, pixels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_that_is_playing_gets_a_name_worth_showing() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(app_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(app_name("chrome.exe"), "Chrome");
        assert_eq!(app_name("MSEdge"), "Edge");
        assert_eq!(app_name("C:\\Program Files\\VideoLAN\\vlc.exe"), "Vlc");
        assert_eq!(app_name("308046B0AF4A39CB"), "");
        assert_eq!(app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "");
        assert_eq!(app_name(""), "");
    }

    #[test]
    #[ignore = "reads what this PC is playing"]
    fn what_is_playing_can_be_read() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let session = Manager::RequestAsync().ok().and_then(|asked| asked.join().ok()).and_then(|manager| manager.GetCurrentSession().ok());
        let id = session.as_ref().and_then(|session| session.SourceAppUserModelId().ok()).map(|id| id.to_string());
        let read = session.as_ref().and_then(read);
        let cover = read.as_ref().and_then(|(_, properties)| properties.Thumbnail().ok()).and_then(|picture| read_art(&picture, 44)).map(|art| (art.size, art.pixels.len()));
        println!("app id {id:?}\n{:?}\ncover {cover:?}", read.map(|(playing, _)| playing));
    }

    /// Listens to this PC's media for a few seconds without touching it, and says how soon the
    /// first news came and how often more did.
    #[test]
    #[ignore = "reads what this PC is playing"]
    fn the_listener_hears_what_is_playing() {
        let mut media = Media::default();
        let started = Instant::now();
        media.ask(None, 44, SendHwnd(0), 0);
        let (mut first, mut heard) = (None, 0);
        while started.elapsed() < Duration::from_secs(5) {
            if DONE.lock().unwrap().is_some() && media.arrived() {
                first.get_or_insert(started.elapsed());
                heard += 1;
                println!("{:?}: {:?}, cover {:?}", started.elapsed(), media.now, media.art.as_ref().map(|art| art.size));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        media.stop();
        println!("first news after {first:?}, {heard} changes heard");
    }

    #[test]
    fn news_from_before_the_newest_command_changes_nothing() {
        let mut media = Media { commands: 4, ..Media::default() };
        let playing = Playing { title: "Song".into(), artist: "Band".into(), app: "Spotify".into(), playing: true, can_next: true, can_previous: false };
        *DONE.lock().unwrap() = Some(Answer { commands: 3, playing: Some(playing.clone()), art: None });
        assert!(!media.arrived());
        assert!(media.now.is_none());
        *DONE.lock().unwrap() = Some(Answer { commands: 4, playing: Some(playing.clone()), art: Some((playing.key(), Some(Art { size: 1, pixels: vec![0; 4] }))) });
        assert!(media.arrived());
        assert_eq!(media.now, Some(playing));
        assert!(media.art.is_some());
        // Nothing playing any more: the cover goes with it.
        *DONE.lock().unwrap() = Some(Answer { commands: 4, playing: None, art: None });
        assert!(media.arrived());
        assert!(media.now.is_none() && media.art.is_none());
        // A cover that was read isn't lost when newer news comes before the window took it.
        let playing = Playing { title: "Song".into(), artist: "Band".into(), app: "Spotify".into(), playing: true, can_next: true, can_previous: false };
        let live = LIVE.load(std::sync::atomic::Ordering::SeqCst);
        publish(Answer { commands: 4, playing: Some(playing.clone()), art: Some((playing.key(), Some(Art { size: 1, pixels: vec![0; 4] }))) }, live);
        publish(Answer { commands: 4, playing: Some(Playing { playing: false, ..playing.clone() }), art: None }, live);
        assert!(media.arrived());
        assert!(media.art.is_some() && media.now.as_ref().is_some_and(|now| !now.playing));

        // News is taken only from the listener that's listening, and a cover is always kept.
        use std::sync::atomic::Ordering;
        let song = |title: &str, playing: bool| Playing { title: title.into(), artist: "NF".into(), app: "Music".into(), playing, can_next: true, can_previous: true };
        let cover = |of: &Playing| Some((of.key(), Some(Art { size: 1, pixels: vec![0; 4] })));
        let mut media = Media::default();
        *DONE.lock().unwrap() = None;
        let live = LIVE.fetch_add(1, Ordering::SeqCst) + 1;
        // A listener that has been told to stop has nothing more to say.
        assert!(!publish(Answer { commands: 0, playing: Some(song("Old", true)), art: None }, live - 1));
        assert!(!media.arrived());
        // The one listening is heard.
        assert!(publish(Answer { commands: 0, playing: Some(song("Lie", true)), art: cover(&song("Lie", true)) }, live));
        assert!(media.arrived());
        assert_eq!(media.now.as_ref().map(|now| now.title.as_str()), Some("Lie"));
        // A press came while the next song's cover was being read: what that reading says of
        // play and pause is old, but the cover is that song's, and it's kept.
        media.commands = 1;
        media.now.as_mut().unwrap().playing = false;
        let next = song("Hope", true);
        assert!(publish(Answer { commands: 0, playing: Some(next.clone()), art: cover(&next) }, live));
        assert!(media.arrived(), "the cover changed");
        assert_eq!(media.art_of, next.key());
        assert_eq!(media.now.as_ref().map(|now| (now.title.as_str(), now.playing)), Some(("Lie", false)), "the press is still what shows");
        // And what's read after the press is taken whole.
        assert!(publish(Answer { commands: 1, playing: Some(song("Hope", false)), art: None }, live));
        assert!(media.arrived());
        assert_eq!(media.now.as_ref().map(|now| now.title.as_str()), Some("Hope"));
        assert!(media.art.is_some());
    }
}
