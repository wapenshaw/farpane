//! Signing in to a Mac, for the start window and for a desktop that changes
//! how it is connected.

use std::fmt;
use std::sync::Arc;
use std::thread;

use async_channel::{Receiver, Sender};
use farpane_session::{
    Address, Cause, Cursor, Event, Fault, Login, Mode, Monitor, Options, Route, Session, Stage,
    close_in_background,
};
use zeroize::Zeroizing;

use crate::auto::{self, Facts, Pick};
use crate::macs::Mac;
use crate::own_names;

#[derive(Clone)]
pub struct Access {
    pub address: Address,
    pub user: String,
    pub password: Zeroizing<String>,
    /// What is to decode the video on this PC, if the user chose that.
    pub decoder: Option<Route>,
}

/// What a look at a Mac's screens gave.
pub enum Seen {
    Monitors(Vec<Monitor>),
    /// It would need the consent of someone there.
    InUse,
}

/// Why there was nothing to see.
pub struct Unseen {
    /// The Mac answered at all.
    pub reached: bool,
    pub cause: Cause,
    pub why: String,
    pub again: bool,
}

/// Why a connection did not open, and whether a new try may help.
pub struct Failure {
    pub why: String,
    pub again: bool,
    /// Set when the video mode itself failed.
    pub fault: Option<Fault>,
}

/// How often to hold the Mac again after that connection was lost.
const HOLDS: usize = 3;

/// What the Mac is asked to keep the video to that comes along with the sound, in
/// bits a second. The sound comes on top, and the real Mac still sent all of it with
/// less video.
const BESIDE_SOUND: u32 = 1_000_000;

/// A connection that only holds the Mac. It closes when this is dropped.
pub struct Held {
    session: Arc<Session>,
    events: Receiver<Event>,
}

impl Held {
    /// Waits until it ends, and says how.
    async fn end(&self) -> End {
        loop {
            match self.events.recv().await {
                Ok(Event::Ended {
                    why, again, by_mac, ..
                }) => return End { why, again, by_mac },
                Ok(_) => {}
                Err(_) => return End::default(),
            }
        }
    }
}

/// How a connection ended, as the session tells it. The rule of when to connect
/// again is the session's, for each kind of connection.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct End {
    pub why: String,
    pub again: bool,
    /// The Mac or someone at it decided so.
    pub by_mac: bool,
}

impl Drop for Held {
    fn drop(&mut self) {
        close_in_background(Arc::clone(&self.session), |_| {});
    }
}

/// Why the Mac is not held.
#[derive(Debug, PartialEq, Eq)]
pub enum NotHeld {
    /// It would need the consent of someone there.
    InUse,
    Failed(End),
}

impl fmt::Display for NotHeld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InUse => "Someone else is using the Mac now, and would have to agree.",
            Self::Failed(end) => &end.why,
        })
    }
}

/// What happens before a session opens.
pub enum Step {
    Stage(Stage),
    Monitors(Vec<Monitor>),
}

/// A session that works, and what it reports.
pub struct Link {
    pub session: Session,
    pub events: Receiver<Event>,
    /// For endings that the session does not know of.
    pub failures: Sender<Event>,
    /// What the Mac calls itself.
    pub name: String,
    pub size: (u16, u16),
    /// Whether this PC may control it.
    pub control: bool,
    /// Someone else is using the Mac and agreed to share it.
    pub shared: bool,
    /// The shape that the Mac's pointer had when it opened, or `None` for the arrow.
    pub pointer: Option<Cursor>,
    /// With a virtual screen, how the monitors were before.
    pub before: Option<Vec<Monitor>>,
    /// What Auto chose, if the Mac is set to Auto.
    pub pick: Option<Pick>,
}

/// What the Mac is told is viewing it. The session keeps the whole of it out of the
/// log, so without a computer's name it must not be the product's name alone, which
/// would then be hidden wherever it is written.
fn viewer(computer: Option<String>) -> String {
    match computer {
        Some(name) => format!("Farpane on {name}"),
        None if cfg!(windows) => "Farpane on Windows".into(),
        None => "Farpane on Linux".into(),
    }
}

/// Why a session ended, for the user. The decoder's own words can name a folder in the
/// user's home, so the window says only that it did not load.
fn said(why: String, cause: Cause) -> String {
    if cause == Cause::NoFFmpeg {
        return "Smooth needs FFmpeg, which did not load here. Standard works without it.".into();
    }
    why
}

/// Whether this PC can decode the video of Smooth. The first time this loads FFmpeg, which
/// takes too long for the window's thread.
async fn decodes() -> bool {
    let (done, answer) = async_channel::bounded(1);
    // Without a thread, `done` is dropped, and the answer is no.
    let _ = thread::Builder::new()
        .name("farpane-decodes".into())
        .spawn(move || done.try_send(farpane_session::decodes()));
    answer.recv().await.unwrap_or(false)
}

impl Access {
    fn login(&self) -> Login {
        Login {
            username: self.user.clone(),
            password: self.password.clone(),
            viewer: viewer(own_names::computer()),
        }
    }

    /// The session, with what tells its events and what hears them. As long as someone
    /// could still tell, whoever hears them waits for more.
    fn start(&self, options: Options) -> (Session, Sender<Event>, Receiver<Event>) {
        let (sender, events) = async_channel::unbounded();
        let tell = sender.clone();
        let session = Session::start(self.address.clone(), self.login(), options, move |event| {
            // Nobody listens any more once the window has closed.
            let _ = tell.try_send(event);
        });
        (session, sender, events)
    }

    /// Whether the Mac still has this address and user. What asks it again later has to look
    /// first, as the user may have changed them since.
    pub fn is_for(&self, mac: &Mac) -> bool {
        let address = mac.address.parse::<Address>();
        address.is_ok_and(|address| address.is_same(&self.address)) && mac.user.trim() == self.user
    }

    /// Sign in only to see which monitors the Mac has. If someone else is using
    /// it, they are not asked.
    pub async fn monitors(&self) -> Result<Seen, Unseen> {
        log::info!("looking which monitors the Mac has");
        let options = Options {
            control: false,
            ask: false,
            ..Mode::Standard.into()
        };
        let (_session, _, events) = self.start(options);
        let mut reached = false;
        while let Ok(event) = events.recv().await {
            match event {
                Event::Monitors(monitors) => return Ok(Seen::Monitors(monitors)),
                Event::Stage(Stage::WaitingForPerson) => return Ok(Seen::InUse),
                Event::Stage(stage) => reached = stage != Stage::Connecting,
                Event::Ended {
                    why, again, cause, ..
                } => {
                    return Err(Unseen {
                        reached,
                        cause,
                        why,
                        again,
                    });
                }
                _ => {}
            }
        }
        let why = "The Mac did not say which screens it has.".into();
        Err(Unseen {
            reached,
            cause: Cause::Other,
            why,
            again: false,
        })
    }

    /// Open a connection that only brings the Mac's sound, beside a session that has
    /// none. The Mac sends sound only along with video, so that gets as little of the
    /// network as it takes, and nobody sees it. Nobody is asked either.
    pub fn hear(&self) -> (Session, Receiver<Event>) {
        log::info!("connecting for the sound");
        let options = Options {
            control: false,
            ask: false,
            most_bits: BESIDE_SOUND,
            decoder: self.decoder,
            ..Mode::HighPerformance(None).into()
        };
        let (session, _, events) = self.start(options);
        (session, events)
    }

    /// Open a connection that only holds the Mac, while one session ends before
    /// the next can start. A Mac that was locked when a viewer came locks itself
    /// again once none is left. Nobody is asked.
    pub async fn hold(&self) -> Result<Held, NotHeld> {
        log::info!("holding the Mac between two sessions");
        let options = Options {
            control: false,
            ask: false,
            sound: false,
            ..Mode::Standard.into()
        };
        let (session, _, events) = self.start(options);
        let held = Held {
            session: Arc::new(session),
            events,
        };
        while let Ok(event) = held.events.recv().await {
            match event {
                Event::Opened { .. } => {
                    // It needs no pictures.
                    held.session.set_visible(false);
                    return Ok(held);
                }
                Event::Stage(Stage::WaitingForPerson) => return Err(NotHeld::InUse),
                Event::Ended {
                    why, again, by_mac, ..
                } => return Err(NotHeld::Failed(End { why, again, by_mac })),
                _ => {}
            }
        }
        Err(NotHeld::Failed(End {
            why: "The Mac did not let Farpane connect once more.".into(),
            ..End::default()
        }))
    }

    /// Hold the Mac until this is dropped. If the network loses that connection, it
    /// is made again, a few times. `wait` is the time after a try that failed. Gives
    /// the reason if the Mac or someone at it wants no connection, and `None` if the
    /// Mac just cannot be held any more.
    pub async fn keep_holding<W: Future<Output = ()>>(
        &self,
        mut held: Held,
        wait: impl Fn() -> W,
    ) -> Option<String> {
        let mut tries = HOLDS;
        loop {
            let mut end = held.end().await;
            log::warn!("the connection that held the Mac ended: {}", end.why);
            held = loop {
                if end.by_mac {
                    return Some(end.why);
                }
                if !end.again || tries == 0 {
                    return None;
                }
                tries -= 1;
                match self.hold().await {
                    Ok(next) => break next,
                    Err(NotHeld::InUse) => return None,
                    Err(NotHeld::Failed(next)) => {
                        log::warn!("the Mac is not held: {}", next.why);
                        if next.again {
                            wait().await;
                        }
                        end = next;
                    }
                }
            };
        }
    }

    /// Connect without enabling input until the window takes ownership.
    /// `before` is how the monitors were before a virtual screen changed them.
    /// `ask` lets the person at the Mac be asked to share, which an automatic
    /// try must not do.
    pub async fn connect(
        &self,
        mac: &Mac,
        mut before: Option<Vec<Monitor>>,
        ask: bool,
        mut on_step: impl FnMut(Step),
    ) -> Result<Link, Failure> {
        // macOS turns its monitors off for a virtual screen, and does not always
        // bring them back as they were.
        if mac.new_screen().is_some() && before.is_none() {
            before = match self.monitors().await {
                Ok(Seen::Monitors(monitors)) => Some(monitors),
                Ok(Seen::InUse) => None,
                Err(unseen) => {
                    return Err(Failure {
                        why: unseen.why,
                        again: unseen.again,
                        fault: None,
                    });
                }
            };
        }
        let (session, failures, events) = self.start(Options {
            decoder: self.decoder,
            ask,
            ..mac.options()
        });
        let (mut shared, mut pointer) = (false, None);
        while let Ok(event) = events.recv().await {
            match event {
                Event::Stage(stage) => {
                    shared |= stage == Stage::WaitingForPerson;
                    on_step(Step::Stage(stage));
                }
                Event::Monitors(monitors) => on_step(Step::Monitors(monitors)),
                Event::Opened {
                    name,
                    size,
                    control,
                } => {
                    return Ok(Link {
                        session,
                        events,
                        failures,
                        name,
                        size,
                        control,
                        shared,
                        pointer,
                        before,
                        pick: None,
                    });
                }
                Event::Cursor(shape) => pointer = shape,
                Event::Ended {
                    why,
                    again,
                    fault,
                    cause,
                    ..
                } => {
                    let why = said(why, cause);
                    return Err(Failure { why, again, fault });
                }
                Event::Resizing
                | Event::Resized(_)
                | Event::Asleep(_)
                | Event::Silent(_)
                | Event::Audible
                | Event::Struggling
                | Event::Quiet(_)
                | Event::Clipboard { .. }
                | Event::ClipboardChanged
                | Event::Formats(_)
                | Event::ClipboardTooLarge
                | Event::ClipboardSecret
                | Event::ClipboardPicture(_)
                | Event::ClipboardPictureTooLarge
                | Event::Files(_) => {}
            }
        }
        Err(Failure {
            why: "The connection ended before the Mac's screen opened.".into(),
            again: false,
            fault: None,
        })
    }

    /// Connect with the picture the Mac is set to. With Auto, the first choice is
    /// made here. A failure of Smooth moves to Standard only if the same screen
    /// stays. Otherwise the user is told why, and that Standard is the way on.
    pub async fn connect_chosen(
        &self,
        mac: &Mac,
        before: Option<Vec<Monitor>>,
        ask: bool,
        mut on_step: impl FnMut(Step),
    ) -> Result<Link, Failure> {
        if !mac.auto {
            return self.connect(mac, before, ask, on_step).await;
        }
        let facts = Facts::of(mac, decodes().await);
        let mut pick = auto::first(facts);
        loop {
            if pick.ask {
                return Err(refused(&pick));
            }
            let resolved = mac.resolved(pick.picture);
            let tried = self
                .connect(&resolved, before.clone(), ask, &mut on_step)
                .await;
            let failure = match tried {
                Ok(mut link) => {
                    link.pick = Some(pick);
                    return Ok(link);
                }
                Err(failure) => failure,
            };
            match failure
                .fault
                .and_then(|fault| auto::after(facts, pick.picture, fault))
            {
                Some(next) if next.ask => return Err(refused(&next)),
                Some(next) => {
                    log::info!("{}", next.why);
                    pick = next;
                }
                None => return Err(failure),
            }
        }
    }
}

/// The failure to show when Auto would have to drop a virtual screen.
fn refused(pick: &Pick) -> Failure {
    Failure {
        why: format!(
            "{} A virtual screen needs it. Choose one of the Mac's own monitors instead.",
            pick.why
        ),
        again: false,
        fault: None,
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use fake_mac::{Desktop, Fault, PASSWORD, Script, USER, serve_one};

    use crate::block_on::within;
    use crate::macs::Picture;

    use super::*;

    #[test]
    fn a_viewer_without_a_computers_name_does_not_have_the_products_name_hidden() {
        assert_eq!(viewer(Some("Den".into())), "Farpane on Den");
        assert_ne!(viewer(None), "Farpane");
        assert!(viewer(None).starts_with("Farpane on "));
    }

    #[test]
    fn nothing_is_said_of_folders_when_the_video_decoder_is_missing() {
        let why = "/home/x/ffmpeg/a.so: missing, while loading FFmpeg";
        assert!(!said(why.into(), Cause::NoFFmpeg).contains("/home"));
        let other = "The Mac hung up.";
        assert_eq!(said(other.into(), Cause::Other), other);
    }

    const PATIENCE: Duration = Duration::from_secs(20);

    /// A Mac that answers one connection after another as these say, and tells of
    /// each that has ended.
    fn mac(scripts: Vec<Script>) -> (Access, mpsc::Receiver<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().expect("its port").port();
        let (ended, ends) = mpsc::channel();
        thread::spawn(move || {
            for script in scripts {
                let _ = serve_one(&listener, &script);
                let _ = ended.send(());
            }
        });
        let access = Access {
            address: Address {
                host: "127.0.0.1".into(),
                port,
            },
            user: USER.into(),
            password: PASSWORD.to_owned().into(),
            decoder: None,
        };
        (access, ends)
    }

    #[test]
    fn a_later_look_needs_the_mac_as_it_was() {
        let (access, _ends) = mac(Vec::new());
        let saved = Mac {
            address: format!("127.0.0.1:{}", access.address.port),
            user: format!(" {USER} "),
            ..Mac::default()
        };
        assert!(access.is_for(&saved));
        let elsewhere = Mac {
            address: "127.0.0.1:1".into(),
            ..saved.clone()
        };
        let another_user = Mac {
            user: "sam".into(),
            ..saved
        };
        assert!(!access.is_for(&elsewhere) && !access.is_for(&another_user));
    }

    #[test]
    fn a_mac_is_held_until_that_is_dropped() {
        let (access, ends) = mac(vec![Script::default()]);
        let held = within(PATIENCE, access.hold()).expect("an answer");
        let held = held.unwrap_or_else(|why| panic!("{why}"));
        assert!(ends.recv_timeout(Duration::from_millis(300)).is_err());
        drop(held);
        ends.recv_timeout(PATIENCE).expect("the end");
    }

    #[test]
    fn why_a_mac_is_not_held_is_told() {
        let refuses = Script {
            fault: Fault::RefusedResult,
            ..Script::default()
        };
        let hangs_up = Script {
            fault: Fault::Hangup,
            ..Script::default()
        };
        for script in [refuses, hangs_up] {
            let (access, _ends) = mac(vec![script]);
            match within(PATIENCE, access.hold()).expect("an answer") {
                Err(NotHeld::Failed(end)) => assert!(!end.why.is_empty()),
                Err(other) => panic!("{other}"),
                Ok(_) => panic!("it is held"),
            }
        }
        let in_use = Script {
            in_use: Some(vec![true]),
            ..Script::default()
        };
        let (access, _ends) = mac(vec![in_use]);
        let held = within(PATIENCE, access.hold()).expect("an answer");
        assert_eq!(held.err(), Some(NotHeld::InUse), "nobody is asked");
    }

    /// A Mac that is held, and then loses the connection as this says.
    fn held_until(fault: Fault, then: Vec<Script>) -> (Access, mpsc::Receiver<()>, Held) {
        let first = Script {
            fault,
            ..Script::default()
        };
        let (access, ends) = mac([first].into_iter().chain(then).collect());
        let held = within(PATIENCE, access.hold()).expect("an answer");
        (access, ends, held.unwrap_or_else(|why| panic!("{why}")))
    }

    fn several(like: fn() -> Script) -> Vec<Script> {
        (0..3).map(|_| like()).collect()
    }

    fn refusing() -> Script {
        Script {
            fault: Fault::RefusedResult,
            ..Script::default()
        }
    }

    fn at_once() -> std::future::Ready<()> {
        std::future::ready(())
    }

    #[test]
    fn a_connection_that_someone_at_the_mac_ended_is_not_made_again() {
        // The Mac would let every other connection in.
        let (access, ends, held) = held_until(Fault::EndedThere, several(Script::default));
        let kept = within(PATIENCE, access.keep_holding(held, at_once)).expect("an end");
        assert_eq!(
            kept.as_deref(),
            Some("Someone at the Mac ended the session.")
        );
        ends.recv_timeout(PATIENCE).expect("the first end");
        // Any other connection would end too, as nothing holds it.
        assert!(ends.recv_timeout(Duration::from_secs(1)).is_err());
    }

    #[test]
    fn a_mac_is_held_again_after_the_network_lost_that_connection() {
        let (access, ends, held) = held_until(Fault::ResetSoon, vec![Script::default()]);
        // Not done, as the second connection still holds it.
        let kept = within(Duration::from_secs(3), access.keep_holding(held, at_once));
        assert!(kept.is_none(), "it gave up");
        // The first was lost, and the second ended as this stopped.
        ends.recv_timeout(PATIENCE).expect("the first end");
        ends.recv_timeout(PATIENCE).expect("the second end");
    }

    #[test]
    fn a_refusal_after_a_lost_connection_is_final() {
        let (access, ends, held) = held_until(Fault::ResetSoon, several(refusing));
        let kept = within(PATIENCE, access.keep_holding(held, at_once)).expect("an end");
        assert!(kept.expect("why").contains("refused the sign-in"));
        ends.recv_timeout(PATIENCE).expect("the first end");
        ends.recv_timeout(PATIENCE).expect("the refusal");
        assert!(ends.recv_timeout(Duration::from_secs(1)).is_err());
    }

    #[test]
    fn holding_stops_after_a_few_tries() {
        // Nobody answers after the first.
        let (access, _ends, held) = held_until(Fault::ResetSoon, Vec::new());
        let kept = within(PATIENCE, access.keep_holding(held, at_once));
        assert_eq!(
            kept,
            Some(None),
            "it still tries, or says that the Mac wanted this"
        );
    }

    #[test]
    fn the_shape_of_the_pointer_that_comes_before_the_picture_is_kept() {
        let (access, _ends) = mac(vec![Script {
            desktop: Desktop::Shapes,
            ..Script::default()
        }]);
        let like = Mac {
            auto: false,
            picture: Picture::Standard,
            ..Mac::default()
        };
        let link = within(PATIENCE, access.connect(&like, None, true, |_| {}));
        let link = link
            .expect("an answer")
            .unwrap_or_else(|end| panic!("{}", end.why));
        assert_eq!(link.pointer.expect("a shape").size, (2, 2));
    }

    #[test]
    fn a_connection_that_is_given_up_before_it_opens_does_not_go_on() {
        // This Mac lets the user in and then never goes on.
        let slow = Script {
            fault: Fault::NoKey,
            ..Script::default()
        };
        let (access, ends) = mac(vec![slow]);
        // Needs no FFmpeg, unlike Smooth.
        let like = Mac {
            auto: false,
            picture: Picture::Standard,
            ..Mac::default()
        };
        let connecting = access.connect_chosen(&like, None, true, |_| {});
        assert!(within(Duration::from_millis(500), connecting).is_none());
        ends.recv_timeout(Duration::from_secs(5)).expect("the end");
    }
}
