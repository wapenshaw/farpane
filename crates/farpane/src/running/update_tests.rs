//! Updates as Farpane runs them, with a server on this PC and nothing that runs a file.
//! What arrives over the network does so on threads of its own, so the tests wait for it,
//! within a limit.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use std::{fs, io};

use gpui::TestAppContext;

use super::tests::{A, Farpane, Trouble, wait};
use super::updates::{CHECK_EVERY, FIRST_CHECK};
use super::{Install, Last, News, Setup, Step};
use crate::update::tests::{Answer, Server, payload};
use crate::update::{Place, Problem, Restart, Started};

const LONG: Duration = Duration::from_secs(30);

fn place(settings: &Path) -> Option<Place> {
    Some(Place {
        part: settings.join("update/part"),
        ready: settings.join("update/ready"),
        target: None,
    })
}

/// A Farpane that asks `server`, and how often it would have run an installer.
struct Updating {
    farpane: Farpane,
    server: Server,
    installs: Rc<Cell<usize>>,
}

/// Set it up with an installation that only counts.
fn set_up(
    farpane: &Farpane,
    server: &Server,
    automatic: bool,
    cx: &mut TestAppContext,
) -> Rc<Cell<usize>> {
    let installs = Rc::new(Cell::new(0));
    let counts = installs.clone();
    let install: Install = Rc::new(move |_, _, _| {
        counts.set(counts.get() + 1);
        Ok(None)
    });
    set_up_with(farpane, server, install, automatic, cx);
    installs
}

fn set_up_with(
    farpane: &Farpane,
    server: &Server,
    install: Install,
    automatic: bool,
    cx: &mut TestAppContext,
) {
    let setup = Setup {
        source: server.source(),
        settings: farpane.folder.0.clone(),
        restart: Restart::default(),
        place,
        install,
        automatic,
    };
    cx.executor().allow_parking();
    farpane
        .running
        .update(cx, |this, cx| this.set_up_updates(setup, cx));
    cx.run_until_parked();
}

fn updating(cx: &mut TestAppContext) -> Updating {
    let farpane = Farpane::start(cx);
    let server = Server::start();
    server.offers_newer();
    let installs = set_up(&farpane, &server, false, cx);
    Updating {
        farpane,
        server,
        installs,
    }
}

impl Updating {
    fn step(&self, cx: &TestAppContext) -> Option<Step> {
        self.farpane.running.read_with(cx, |this, _| {
            let updates = this.updates().expect("set up");
            updates.newer().map(|newer| newer.step)
        })
    }

    fn until(
        &self,
        what: &str,
        cx: &mut TestAppContext,
        is: impl Fn(&Self, &TestAppContext) -> bool,
    ) {
        let began = Instant::now();
        loop {
            cx.run_until_parked();
            if is(self, cx) {
                return;
            }
            assert!(began.elapsed() < LONG, "still waiting for {what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn check(&self, cx: &mut TestAppContext) {
        self.farpane
            .running
            .update(cx, |this, cx| this.check_for_updates(cx));
        self.until("the check", cx, |this, cx| {
            this.farpane.running.read_with(cx, |running, _| {
                running
                    .updates()
                    .is_some_and(|updates| !updates.is_checking())
            })
        });
    }

    fn download(&self, cx: &mut TestAppContext) {
        self.check(cx);
        self.farpane
            .running
            .update(cx, |this, cx| this.download_update(cx));
        self.until("the download", cx, |this, cx| {
            this.step(cx) == Some(Step::Ready)
        });
    }

    fn install(&self, cx: &mut TestAppContext) {
        self.farpane
            .running
            .update(cx, |this, cx| this.install_update(cx));
    }

    /// Give the answer of an installation time to arrive.
    fn settle(&self, cx: &mut TestAppContext) {
        self.until("the check of the file", cx, |this, cx| {
            this.step(cx) != Some(Step::Installing) || this.installs.get() > 0
        });
    }

    fn file(&self, name: &str) -> bool {
        self.farpane.folder.0.join(name).exists()
    }
}

#[gpui::test]
fn it_installs_after_a_download_and_ends_farpane_once(cx: &mut TestAppContext) {
    let test = updating(cx);
    test.download(cx);
    assert!(test.file("update/ready") && !test.file("update/part"));
    assert_eq!(
        fs::read(test.farpane.folder.0.join("update/ready")).unwrap(),
        payload()
    );
    test.install(cx);
    test.settle(cx);
    assert_eq!(test.installs.get(), 1);
    assert_eq!(test.farpane.ends(), 1);
}

/// Each of these keeps a Mac busy, in the order in which the user can meet them.
#[gpui::test]
fn nothing_is_installed_while_a_mac_is_busy(cx: &mut TestAppContext) {
    let test = updating(cx);
    test.download(cx);
    let farpane = &test.farpane;
    let refused = |cx: &mut TestAppContext| {
        test.install(cx);
        cx.run_until_parked();
        assert_eq!(test.step(cx), Some(Step::Ready));
        assert_eq!(test.installs.get(), 0);
    };
    // A window of a Mac, then its session that still closes.
    farpane.open(A, None, cx);
    refused(cx);
    let close = farpane.leave(A, true, cx);
    refused(cx);
    farpane.verdict(close, Some(true), cx);
    // A sign-in, which has no window yet.
    let signing_in = farpane.running.read_with(cx, |this, _| this.signing_in());
    refused(cx);
    drop(signing_in);
    // The last session ends, and then the user clicks.
    test.install(cx);
    test.settle(cx);
    assert_eq!(test.installs.get(), 1);
}

#[gpui::test]
fn a_session_that_starts_after_the_click_stops_the_installation(cx: &mut TestAppContext) {
    let test = updating(cx);
    test.download(cx);
    test.install(cx);
    // Before the file was checked once more, the user connects.
    let signing_in = test
        .farpane
        .running
        .read_with(cx, |this, _| this.signing_in());
    test.until("the check of the file", cx, |this, cx| {
        this.step(cx) == Some(Step::Ready)
    });
    assert_eq!(test.installs.get(), 0);
    assert_eq!(test.farpane.ends(), 0);
    drop(signing_in);
    test.install(cx);
    test.settle(cx);
    assert_eq!(test.installs.get(), 1);
}

#[gpui::test]
fn a_file_that_was_changed_since_is_not_run(cx: &mut TestAppContext) {
    let test = updating(cx);
    test.download(cx);
    fs::write(test.farpane.folder.0.join("update/ready"), "other").unwrap();
    test.install(cx);
    test.until("the refusal", cx, |this, cx| {
        this.step(cx) == Some(Step::Offered)
    });
    assert_eq!(test.installs.get(), 0);
    assert!(!test.file("update/ready"));
    assert!(test.problem(cx).is_some());
}

#[gpui::test]
fn nothing_is_installed_while_changes_cannot_be_saved(cx: &mut TestAppContext) {
    let test = updating(cx);
    test.download(cx);
    test.farpane.disk.trouble.set(Trouble::Write);
    test.farpane.rename(A, "Studio", cx);
    test.install(cx);
    cx.run_until_parked();
    assert_eq!(test.step(cx), Some(Step::Ready));
    assert_eq!(test.installs.get(), 0);
}

#[gpui::test]
fn one_thing_about_updates_goes_on_at_a_time(cx: &mut TestAppContext) {
    let test = updating(cx);
    test.farpane.running.update(cx, |this, cx| {
        this.check_for_updates(cx);
        this.check_for_updates(cx);
        this.download_update(cx);
    });
    test.until("the check", cx, |this, cx| {
        this.step(cx) == Some(Step::Offered)
    });
    assert_eq!(test.server.requests().len(), 1);
    let half = payload()[..1000].to_vec();
    test.server
        .answer("/file", Answer::Stall(payload().len() as u64, half));
    test.farpane.running.update(cx, |this, cx| {
        this.download_update(cx);
        this.download_update(cx);
        this.check_for_updates(cx);
    });
    test.until("the download", cx, |this, _| {
        this.server.requests().len() > 1
    });
    thread::sleep(Duration::from_millis(100));
    assert_eq!(test.server.requests().len(), 2);
    test.farpane
        .running
        .update(cx, |this, _| this.cancel_download());
    test.until("the cancelled download", cx, |this, cx| {
        this.step(cx) == Some(Step::Offered)
    });
    assert!(!test.file("update/part") && !test.file("update/ready"));
}

#[gpui::test]
fn an_update_that_is_left_behind_goes_at_the_next_start(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    for name in ["update/part", "update/ready", "update/another"] {
        // Made as a download makes it, as Linux clears nothing else away.
        drop(crate::update::create(&farpane.folder.0.join(name)).unwrap());
    }
    set_up(&farpane, &Server::start(), false, cx);
    let left = |name: &str| farpane.folder.0.join(name).exists();
    assert!(!left("update/part") && !left("update/ready"));
    assert!(left("update/another"));
}

#[gpui::test]
fn it_asks_by_itself_only_while_the_setting_is_on(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    let server = Server::start();
    server.answer("/feed.json", Answer::Status(500));
    farpane.running.update(cx, |this, cx| {
        this.set(|store| store.checks_updates = false, cx)
    });
    set_up(&farpane, &server, true, cx);
    wait(FIRST_CHECK + CHECK_EVERY, cx);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(server.requests().len(), 0);

    farpane.running.update(cx, |this, cx| {
        this.set(|store| store.checks_updates = true, cx)
    });
    wait(CHECK_EVERY, cx);
    let last = |cx: &TestAppContext| {
        farpane
            .running
            .read_with(cx, |this, _| this.updates().map(|updates| updates.last()))
    };
    let began = Instant::now();
    while !matches!(last(cx), Some(Last::Failed(_))) {
        assert!(began.elapsed() < LONG, "it did not ask");
        thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    assert_eq!(server.requests().len(), 1);
    assert!(!farpane.news.borrow().contains(&News::Done));
}

#[gpui::test]
fn a_development_build_and_a_build_without_a_feed_do_not_ask_by_themselves(
    cx: &mut TestAppContext,
) {
    let farpane = Farpane::start(cx);
    assert!(
        farpane
            .running
            .read_with(cx, |this, _| this.updates().is_none())
    );
    let server = Server::start();
    set_up(&farpane, &server, false, cx);
    wait(FIRST_CHECK + CHECK_EVERY, cx);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(server.requests().len(), 0);
}

/// Windows can refuse an installer that is not signed, at once or a moment later.
#[gpui::test]
fn farpane_stays_if_the_installer_does_not_start(cx: &mut TestAppContext) {
    let farpane = Farpane::start(cx);
    let server = Server::start();
    server.offers_newer();
    let tries = Rc::new(Cell::new(0));
    let counts = tries.clone();
    let install: Install = Rc::new(move |_, _, _| {
        counts.set(counts.get() + 1);
        let started: Started = match counts.get() {
            1 => return Err(io::Error::from_raw_os_error(4551)),
            2 => Box::new(|| Err(io::Error::other("ended at once"))),
            _ => Box::new(|| Ok(())),
        };
        Ok(Some(started))
    });
    set_up_with(&farpane, &server, install, false, cx);
    let test = Updating {
        farpane,
        server,
        installs: tries,
    };
    test.download(cx);
    for tried in 1..=2 {
        test.install(cx);
        test.until("the failure", cx, |this, cx| {
            this.installs.get() == tried && this.step(cx) == Some(Step::Ready)
        });
        assert_eq!(test.problem(cx), Some(Problem::Start.says()));
        // It is not tried again by itself.
        test.settle(cx);
        assert_eq!((test.installs.get(), test.farpane.ends()), (tried, 0));
    }
    test.install(cx);
    test.until("the end", cx, |this, _| this.farpane.ends() == 1);
}

/// A Farpane with an update, whose installer has started only once the test says so.
fn updating_when_told(cx: &mut TestAppContext) -> (Updating, mpsc::Sender<()>) {
    let farpane = Farpane::start(cx);
    let server = Server::start();
    server.offers_newer();
    let (says, said) = mpsc::channel();
    let said = RefCell::new(Some(said));
    let installs = Rc::new(Cell::new(0));
    let counts = installs.clone();
    let install: Install = Rc::new(move |_, _, _| {
        counts.set(counts.get() + 1);
        let said = said.borrow_mut().take().expect("one installation");
        let started: Started = Box::new(move || said.recv_timeout(LONG).map_err(io::Error::other));
        Ok(Some(started))
    });
    set_up_with(&farpane, &server, install, false, cx);
    let test = Updating {
        farpane,
        server,
        installs,
    };
    (test, says)
}

/// The other order: the installer is being started, and then the user connects.
#[gpui::test]
fn a_session_that_starts_while_setup_starts_keeps_farpane(cx: &mut TestAppContext) {
    let (test, says) = updating_when_told(cx);
    test.download(cx);
    test.install(cx);
    test.until("the start of Setup", cx, |this, cx| {
        this.step(cx) == Some(Step::Installing)
    });
    test.farpane.open(A, None, cx);
    says.send(()).unwrap();
    test.until("its answer", cx, |this, cx| {
        this.step(cx) == Some(Step::Ready)
    });
    assert_eq!(test.farpane.ends(), 0);
}

/// What can come up between the click and the end of Farpane, and has to keep it.
#[derive(Clone, Copy, Debug)]
enum Comes {
    /// A change that the disk does not take.
    Unsaved,
    /// The keeper has not answered yet about a password.
    Password,
}

impl Comes {
    const ALL: [Self; 2] = [Self::Unsaved, Self::Password];

    fn come(self, farpane: &Farpane, cx: &mut TestAppContext) {
        match self {
            Self::Unsaved => {
                farpane.disk.trouble.set(Trouble::Write);
                farpane.rename(A, "Studio", cx);
            }
            Self::Password => {
                let hold = farpane.running.read_with(cx, |it, _| it.hold_passwords());
                hold.hold();
                farpane.running.update(cx, |this, cx| {
                    this.change(A, |mac| mac.remember = true, cx);
                });
                let mac = farpane.known(A, cx).unwrap();
                farpane.running.update(cx, |this, cx| {
                    drop(this.keep_password(&mac, "try", true, cx));
                });
                cx.run_until_parked();
                assert!(hold.waiting() > 0, "the keeper is asked");
            }
        }
    }

    fn go(self, farpane: &Farpane, cx: &mut TestAppContext) {
        match self {
            Self::Unsaved => farpane.disk.trouble.set(Trouble::None),
            Self::Password => {
                let hold = farpane.running.read_with(cx, |it, _| it.hold_passwords());
                while hold.waiting() > 0 {
                    hold.release();
                    cx.run_until_parked();
                }
            }
        }
    }
}

impl Updating {
    fn problem(&self, cx: &TestAppContext) -> Option<&'static str> {
        self.farpane.running.read_with(cx, |this, _| {
            this.updates().and_then(|updates| updates.newer()?.problem)
        })
    }
}

/// On Linux the installation itself puts the new file in place, so nothing may be left to
/// do before that, and not only before Farpane ends.
#[gpui::test]
fn what_comes_up_while_the_file_is_checked_stops_the_installation(cx: &mut TestAppContext) {
    for comes in Comes::ALL {
        let test = updating(cx);
        test.download(cx);
        test.install(cx);
        comes.come(&test.farpane, cx);
        test.until("the check of the file", cx, |this, cx| {
            this.step(cx) == Some(Step::Ready) || this.farpane.is_done()
        });
        assert_eq!(
            (test.installs.get(), test.farpane.ends()),
            (0, 0),
            "{comes:?}"
        );
        assert!(test.problem(cx).is_some(), "{comes:?}");
        // Once that is over, the next click goes through, and nothing was lost.
        comes.go(&test.farpane, cx);
        test.install(cx);
        test.settle(cx);
        assert_eq!(
            (test.installs.get(), test.farpane.ends()),
            (1, 1),
            "{comes:?}"
        );
        assert!(!test.farpane.is_unsaved(cx));
    }
}

/// The same while Setup starts, which Farpane no longer stops. It stays, and Setup waits.
#[gpui::test]
fn what_comes_up_while_setup_starts_keeps_farpane(cx: &mut TestAppContext) {
    for comes in Comes::ALL {
        let (test, says) = updating_when_told(cx);
        test.download(cx);
        test.install(cx);
        test.until("the start of Setup", cx, |this, _| this.installs.get() == 1);
        comes.come(&test.farpane, cx);
        says.send(()).unwrap();
        test.until("its answer", cx, |this, cx| {
            this.step(cx) == Some(Step::Ready) || this.farpane.is_done()
        });
        assert_eq!(test.farpane.ends(), 0, "{comes:?}");
        assert!(test.problem(cx).is_some(), "{comes:?}");
        comes.go(&test.farpane, cx);
    }
}
