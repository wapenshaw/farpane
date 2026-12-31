//! Files that are copied between this PC and the scripted Mac.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{env, fs, process};

use fake_mac::{Done, PASSWORD, Script, Seen, Shelf, listen};
use farpane_session::input::Button;
use farpane_session::{Event, Files, Input, Mode, Options, Session, Text};

mod common;

const PATIENCE: Duration = Duration::from_secs(10);
const ESCAPE: u32 = 0xff1b;

/// A folder for one test, which goes away with it.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Self {
        for number in 0.. {
            let name = format!("farpane-{test}-{}-{number}", process::id());
            let path = env::temp_dir().join(name);
            // Never one that is there already.
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{error}"),
            }
        }
        unreachable!()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    /// All that is in it, by its path from here.
    fn all(&self) -> Vec<(String, Vec<u8>)> {
        let mut all = Vec::new();
        list(&self.0, "", &mut all);
        all.sort();
        all
    }
}

fn list(folder: &Path, before: &str, all: &mut Vec<(String, Vec<u8>)>) {
    for entry in fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{before}{}", entry.file_name().to_str().unwrap());
        if entry.file_type().unwrap().is_dir() {
            all.push((format!("{name}/"), Vec::new()));
            list(&entry.path(), &format!("{name}/"), all);
        } else {
            all.push((name, fs::read(entry.path()).unwrap()));
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Pair {
    session: Session,
    events: Receiver<Event>,
    mac: JoinHandle<Seen>,
}

impl Pair {
    fn new(shelf: Shelf) -> Self {
        Self::with(shelf, Mode::FullQuality.into())
    }

    fn with(shelf: Shelf, options: Options) -> Self {
        let (address, mac) = listen(Script {
            shelf,
            ..Script::default()
        });
        let (session, events) = common::start(address, PASSWORD, options);
        let pair = Self {
            session,
            events,
            mac,
        };
        pair.until(|event| matches!(event, Event::Opened { .. }).then_some(()));
        pair
    }

    fn until<T>(&self, mut wanted: impl FnMut(&Event) -> Option<T>) -> T {
        loop {
            let event = self.events.recv_timeout(PATIENCE).expect("an event");
            if let Some(found) = wanted(&event) {
                return found;
            }
            assert!(!matches!(event, Event::Ended { .. }), "{event:?}");
        }
    }

    fn files(&self) -> Files {
        self.until(|event| match event {
            Event::Files(Files::Moved { .. }) => None,
            Event::Files(files) => Some(files.clone()),
            _ => None,
        })
    }

    /// Where the first came to, and what is missing after the copy.
    fn end(&self) -> (Option<PathBuf>, Option<String>) {
        self.until(|event| match event {
            Event::Files(Files::Ended { place, why, .. }) => {
                Some((place.clone().map(|place| place.0), why.clone()))
            }
            Event::Files(Files::Refused(why)) => panic!("{why}"),
            _ => None,
        })
    }

    fn press(&self, at: (u16, u16)) {
        self.session.input(Input::Press {
            button: Button::Left,
            click: 1,
            at,
        });
    }

    fn close(self) -> Seen {
        common::close(&self.session, self.mac)
    }
}

fn shelf(files: &[(&str, &[u8])]) -> Shelf {
    Shelf {
        files: files
            .iter()
            .map(|(path, bytes)| ((*path).into(), bytes.to_vec()))
            .collect(),
        ..Shelf::default()
    }
}

fn noise(len: usize) -> Vec<u8> {
    (0..len as u32)
        .map(|at| (at.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect()
}

#[test]
fn a_dropped_folder_and_a_file_reach_the_macs_folder_whole() {
    let here = Folder::new("up");
    let big = noise(200_000);
    here.write("Photos/2026/a & b.jpg", &big);
    here.write("Photos/empty.txt", b"");
    fs::create_dir_all(here.0.join("Photos/none")).unwrap();
    let note = here.write("Zoë.txt", b"note");

    let pair = Pair::new(Shelf::default());
    let names = vec!["Photos".into(), "Zoë.txt".into()];
    pair.session.drag_files(names, (5, 6));
    pair.session.input(Input::Move(20, 21));
    pair.session
        .drop_files(vec![here.0.join("Photos"), note], (30, 31));
    match pair.files() {
        Files::Began {
            to_mac,
            name,
            items,
            ..
        } => assert_eq!((to_mac, name, items), (true, Text("Photos".into()), 2)),
        other => panic!("{other:?}"),
    }
    assert_eq!(pair.end(), (None, None));

    let seen = pair.close();
    assert_eq!(seen.drags, [["Photos", "Zo%C3%AB.txt"]]);
    // The pointer is there before the button goes down, and stays down until the end.
    assert_eq!(seen.moves.last(), Some(&(5, 6)));
    assert_eq!(
        seen.done,
        [
            Done::Buttons(1, 1, (5, 6)),
            Done::Drag(1, (20, 21)),
            Done::Buttons(0, 1, (30, 31)),
        ]
    );
    let mut files = seen.files;
    files.sort();
    let at = |name: &str| format!("/Users/alex/Desktop/{name}");
    assert_eq!(
        files,
        [
            (at("Photos/"), vec![]),
            (at("Photos/2026/"), vec![]),
            (at("Photos/2026/a & b.jpg"), big),
            (at("Photos/empty.txt"), vec![]),
            (at("Photos/none/"), vec![]),
            (at("Zoë.txt"), b"note".to_vec()),
        ]
    );
    assert_eq!(seen.stops, []);
}

#[test]
fn many_files_go_and_come_a_few_at_a_time() {
    let here = Folder::new("many");
    let paths: Vec<_> = (0..60)
        .map(|number| here.write(&format!("in/{number}.txt"), &noise(number)))
        .collect();
    let there: Vec<_> = (0..60)
        .map(|number| (format!("/tmp/{number}.txt"), noise(number)))
        .collect();
    // The Mac allows no more than 4 at once, and says so with a panic.
    let pair = Pair::new(Shelf {
        files: there.clone(),
        ..Shelf::default()
    });
    pair.session.put_files(paths, "/tmp".into());
    assert_eq!(pair.end().1, None);
    let out = here.0.join("out");
    let asked = there.iter().map(|(path, _)| path.clone()).collect();
    pair.session.get_files(asked, out.clone());
    assert_eq!(pair.end().1, None);
    assert_eq!(pair.close().files.len(), 60);
    for (path, bytes) in there {
        assert_eq!(fs::read(out.join(&path[5..])).unwrap(), bytes);
    }
}

#[test]
fn copies_of_several_drops_share_the_room_that_the_mac_has() {
    let here = Folder::new("share");
    let paths: Vec<_> = (0..12)
        .map(|number| here.write(&format!("in/{number}"), &noise(100_000)))
        .collect();
    let there: Vec<_> = (0..12)
        .map(|number| (format!("/T/{number}"), noise(100_000)))
        .collect();
    let pair = Pair::new(Shelf {
        files: there.clone(),
        slow: Duration::from_millis(10),
        ..Shelf::default()
    });
    let asked = |numbers: std::ops::Range<usize>| {
        let paths = there[numbers].iter();
        paths.map(|(path, _)| path.clone()).collect::<Vec<_>>()
    };
    let out = |name: &str| here.0.join(name);
    pair.session.get_files(asked(0..6), out("a"));
    pair.session.put_files(paths.clone(), "/tmp".into());
    pair.session.get_files(asked(6..12), out("b"));
    // This one still waits for its turn as it is stopped.
    pair.session.get_files(asked(0..12), out("c"));
    let mut jobs = Vec::new();
    while jobs.len() < 4 {
        if let Files::Began { job, .. } = pair.files() {
            jobs.push(job);
        }
    }
    pair.session.stop_copy(jobs[3]);
    let mut ends = Vec::new();
    while ends.len() < 4 {
        if let Files::Ended { job, why, .. } = pair.files() {
            ends.push((job, why));
        }
    }
    ends.sort();
    let stopped = Some("It was stopped.".into());
    assert_eq!(
        ends,
        [
            (jobs[0], None),
            (jobs[1], None),
            (jobs[2], None),
            (jobs[3], stopped)
        ]
    );
    let seen = pair.close();
    assert_eq!((seen.most_copies, seen.files.len()), (4, 12));
    for (at, (path, bytes)) in there.iter().enumerate() {
        let folder = out(if at < 6 { "a" } else { "b" });
        assert_eq!(&fs::read(folder.join(&path[3..])).unwrap(), bytes);
    }
}

#[test]
fn files_that_leave_the_picture_again_are_not_copied() {
    let pair = Pair::new(Shelf::default());
    pair.session.drag_files(vec!["a.txt".into()], (5, 6));
    pair.session.drag_files_away();
    // Back at once, before the Mac has ended the first drag.
    pair.session.drag_files(vec!["a.txt".into()], (7, 8));
    pair.session.input(Input::Move(9, 9));
    thread::sleep(Duration::from_millis(300));
    pair.session.input(Input::ReleaseAll);
    thread::sleep(Duration::from_millis(300));
    let seen = pair.close();
    assert_eq!(seen.drags.len(), 2);
    let escape = [Done::Key(ESCAPE, true), Done::Key(ESCAPE, false)];
    assert_eq!(seen.done[1..3], escape);
    assert_eq!(seen.done[3], Done::Buttons(0, 1, (5, 6)));
    assert_eq!(seen.done[seen.done.len() - 3..][..2], escape);
    assert!(seen.files.is_empty());
}

#[test]
fn files_let_go_before_the_last_drag_has_ended_start_none_later() {
    // This Mac never says that a drag ended.
    let pair = Pair::new(Shelf {
        lands: None,
        ..Shelf::default()
    });
    pair.session.drag_files(vec!["a.txt".into()], (5, 6));
    pair.session.drag_files_away();
    pair.session.drag_files(vec!["a.txt".into()], (7, 8));
    pair.session.drop_files(vec!["a.txt".into()], (7, 8));
    let why = "The Mac did not take the files. Drag them there again.";
    assert_eq!(pair.files(), Files::Refused(why.into()));
    thread::sleep(Duration::from_millis(1200));
    pair.session.input(Input::Move(20, 20));
    let seen = pair.close();
    assert_eq!(seen.drags.len(), 1);
    assert_eq!(seen.moves.last(), Some(&(20, 20)));
}

#[test]
fn an_unreadable_upload_reply_releases_its_slot_without_waiting_for_timeout() {
    let here = Folder::new("short-upload");
    let pair = Pair::new(Shelf {
        short_upload: true,
        ..Default::default()
    });
    let paths = (0..6).map(|i| here.write(&i.to_string(), &[i])).collect();
    pair.session.put_files(paths, "/T".into());
    let (place, why) = pair.end();
    assert!(place.is_none());
    assert!(why.unwrap().contains("unreadable reply"));
    let seen = pair.close();
    assert_eq!(seen.files.len(), 6);
    assert_eq!(seen.stops.len(), 1);
}

#[test]
fn a_truncated_status_does_not_publish_the_download() {
    let here = Folder::new("short-download");
    let mut remote = shelf(&[("/T/a", b"bad"), ("/T/b", b"good")]);
    remote.short_download = true;
    let pair = Pair::new(remote);
    pair.session
        .get_files(vec!["/T/a".into(), "/T/b".into()], here.0.clone());
    let (place, why) = pair.end();
    assert_eq!(place, Some(here.0.join("b")));
    assert!(why.is_some());
    assert_eq!(here.all(), [("b".into(), b"good".to_vec())]);
    pair.close();
}

#[cfg(windows)]
#[test]
fn stopping_warns_if_another_program_prevents_cleanup() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let here = Folder::new("held-on-stop");
    let mut remote = shelf(&[("/T/film", &noise(3_000_000))]);
    remote.slow = Duration::from_millis(40);
    let pair = Pair::new(remote);
    pair.session
        .get_files(vec!["/T/film".into()], here.0.clone());
    let job = pair.until(|event| match event {
        Event::Files(Files::Moved { job, done, .. }) if *done > 0 => Some(*job),
        _ => None,
    });
    let part = here.0.join("Farpane is copying/1/film");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&part)
        .unwrap();
    pair.session.stop_copy(job);
    let Files::Ended {
        stopped,
        place,
        why,
        ..
    } = pair.files()
    else {
        panic!("no result")
    };
    assert!(!stopped && place.is_none());
    assert!(why.unwrap().contains("Farpane is copying"));
    assert!(!here.0.join("film").exists());
    drop(held);
    pair.close();
}

#[test]
fn view_only_stops_the_copies_that_run() {
    let here = Folder::new("viewonly");
    let mut slow = shelf(&[("/T/film", &noise(3_000_000))]);
    slow.slow = Duration::from_millis(20);
    let pair = Pair::new(slow);
    pair.session
        .get_files(vec!["/T/film".into()], here.0.clone());
    pair.until(|event| match event {
        Event::Files(Files::Moved { done, .. }) if *done > 0 => Some(()),
        _ => None,
    });
    pair.session.set_view_only(true);
    let why = "View only was turned on.";
    assert_eq!(pair.end(), (None, Some(why.into())));
    // What was unfinished is gone by the time this is told.
    assert_eq!(here.all(), []);
    assert_eq!(pair.close().stops.len(), 1);
}

#[test]
fn no_file_comes_after_the_word_that_the_copy_was_stopped() {
    let mut files = vec![("/T/".to_owned(), Vec::new())];
    files.extend((0..1500).map(|number| (format!("/T/{number}"), vec![1; 70])));
    // All of it is here soon, and waits for the disk.
    for (number, after) in [0, 30, 60, 120, 200, 300].into_iter().enumerate() {
        let here = Folder::new("late");
        let pair = Pair::new(Shelf {
            files: files.clone(),
            ..Shelf::default()
        });
        pair.session.get_files(vec!["/T".into()], here.0.clone());
        let Files::Began { job, .. } = pair.files() else {
            panic!("no copy");
        };
        thread::sleep(Duration::from_millis(after));
        match number % 2 {
            0 => pair.session.stop_copy(job),
            _ => pair.session.set_view_only(true),
        }
        let (_, why) = pair.end();
        let there = here.all().len();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(here.all().len(), there);
        // It can have been too late, and then it says so.
        assert_eq!(there, if why.is_none() { 1501 } else { 0 }, "{why:?}");
        pair.close();
    }
}

#[test]
fn what_is_dragged_on_the_mac_can_be_let_go_here() {
    let here = Folder::new("down");
    here.write("Notes/old.txt", b"mine");
    here.write("one.txt", b"mine");
    let big = noise(300_000);
    let mut shelf = shelf(&[
        ("/Users/alex/Notes/", b""),
        ("/Users/alex/Notes/big.bin", &big),
        ("/Users/alex/Notes/sub/", b""),
        ("/Users/alex/Notes/sub/packed.txt", b"packed"),
        ("/Users/alex/Notes/none", b""),
        ("/Users/alex/one.txt", b"one"),
    ]);
    shelf.dragged = vec![vec![
        "/Users/alex/Notes".into(),
        "/Users/alex/one.txt".into(),
    ]];
    let pair = Pair::new(shelf);
    pair.press((5, 5));
    pair.session.input(Input::Move(9, 9));
    assert_eq!(pair.files(), Files::Dragged(2));
    pair.session.take_files(here.0.clone(), (40, 2));
    let (place, why) = pair.end();
    // Nothing that was here is written over.
    let place = place.expect("the first that came");
    assert!(
        ["Notes (2)", "one (2).txt"]
            .map(|name| here.0.join(name))
            .contains(&place)
    );
    assert_eq!(why, None);
    let seen = pair.close();
    assert_eq!(seen.done.last(), Some(&Done::Buttons(0, 1, (40, 2))));
    // The Mac's own drag was over by then.
    assert_eq!(seen.let_go, 0);
    assert_eq!(
        here.all(),
        [
            ("Notes (2)/".into(), vec![]),
            ("Notes (2)/big.bin".into(), big),
            ("Notes (2)/none".into(), vec![]),
            ("Notes (2)/sub/".into(), vec![]),
            ("Notes (2)/sub/packed.txt".into(), b"packed".to_vec()),
            ("Notes/".into(), vec![]),
            ("Notes/old.txt".into(), b"mine".to_vec()),
            ("one (2).txt".into(), b"one".to_vec()),
            ("one.txt".into(), b"mine".to_vec()),
        ]
    );
}

#[test]
fn a_late_first_offer_never_starts_a_copy_on_the_second_drop() {
    let here = Folder::new("overlap-drags");
    let mut remote = shelf(&[("/T/previous", b"old"), ("/T/next", b"new")]);
    remote.dragged = vec![
        vec!["/T/previous".into()],
        vec!["/T/next".into()],
        vec!["/T/next".into()],
    ];
    remote.overlap_drags = true;
    let pair = Pair::new(remote);
    pair.press((5, 5));
    pair.session.input(Input::Move(10, 10));
    pair.session.input(Input::Release {
        button: Button::Left,
        at: (10, 10),
    });
    pair.press((30, 30));
    pair.session.input(Input::Move(40, 40));
    assert_eq!(pair.files(), Files::Dragged(1));
    pair.session.take_files(here.0.clone(), (40, 2));
    let Files::Review { paths, folder } = pair.files() else {
        panic!("must ask first")
    };
    assert_eq!(paths, [Text("/T/previous".into())]);
    assert_eq!(folder.0, here.0);
    assert_eq!(pair.files(), Files::Dragged(0));
    assert_eq!(pair.files(), Files::Dragged(0));
    assert!(here.all().is_empty());
    // Both prior drags have now ended. A fresh one needs no extra confirmation.
    pair.press((30, 30));
    pair.session.input(Input::Move(40, 40));
    assert_eq!(pair.files(), Files::Dragged(1));
    pair.session.take_files(here.0.clone(), (40, 2));
    assert_eq!(pair.end(), (Some(here.0.join("next")), None));
    pair.close();
    assert_eq!(here.all(), [("next".into(), b"new".to_vec())]);
}

#[test]
fn a_drag_never_copies_what_another_one_had() {
    let here = Folder::new("another");
    let mut shelf = shelf(&[("/T/a", b"a"), ("/T/b", b"b"), ("/T/c", b"c")]);
    shelf.dragged = ["/T/a", "/T/b", "/T/c"]
        .map(|path| vec![path.into()])
        .into();
    let pair = Pair::new(shelf);
    let drag = |to| {
        pair.press((5, 5));
        pair.session.input(Input::Move(to, 9));
        assert_eq!(pair.files(), Files::Dragged(1));
    };
    // The Mac ends this one before it is let go here.
    drag(9);
    for key in [
        Input::KeyDown("escape".into(), Default::default()),
        Input::KeyUp("escape".into()),
    ] {
        pair.session.input(key);
    }
    assert_eq!(pair.files(), Files::Dragged(0));
    pair.session.take_files(here.0.clone(), (40, 2));
    let why = "The Mac did not hand over the files. Drag them here again.";
    assert_eq!(pair.files(), Files::Refused(why.into()));
    // This one stays on the Mac.
    drag(10);
    pair.session.input(Input::Release {
        button: Button::Left,
        at: (10, 9),
    });
    assert_eq!(pair.files(), Files::Dragged(0));
    thread::sleep(Duration::from_millis(200));
    assert_eq!(here.all(), []);
    // Only the last is let go here.
    drag(11);
    pair.session.take_files(here.0.clone(), (40, 2));
    assert_eq!(pair.end(), (Some(here.0.join("c")), None));
    assert_eq!(pair.close().let_go, 1);
    assert_eq!(here.all(), [("c".into(), b"c".to_vec())]);
}

#[test]
fn a_file_has_to_be_as_long_as_the_mac_said() {
    let here = Folder::new("length");
    let too_much = Some("The Mac sent more than it said.");
    let too_little = Some("A file from the Mac did not come whole.");
    for (more, resource, wanted) in [
        (0, 0, None),
        (5, 5, None),
        (1, 0, too_much),
        (6, 5, too_much),
        (4, 5, too_little),
    ] {
        let mut shelf = shelf(&[("/T/a", b"four")]);
        shelf.more = (vec![1; more], resource);
        let pair = Pair::new(shelf);
        pair.session
            .get_files(vec!["/T/a".into()], here.0.join("out"));
        assert_eq!(pair.end().1.as_deref(), wanted, "{more} of {resource}");
        pair.close();
        let all = match wanted {
            None => vec![("out/".into(), vec![]), ("out/a".into(), b"four".to_vec())],
            Some(_) => vec![("out/".into(), vec![])],
        };
        assert_eq!(here.all(), all);
        fs::remove_dir_all(here.0.join("out")).unwrap();
    }
}

/// A link to a folder, of the kind that needs no special rights.
fn link(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    assert!(
        process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([at, to])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn links_are_left_out_wherever_they_are() {
    let here = Folder::new("links");
    let note = here.write("private/note.txt", b"private");
    here.write("T/a.txt", b"a");
    link(&here.0.join("private"), &here.0.join("T").join("inside"));
    link(&here.0.join("private"), &here.0.join("folder"));
    let mut links = vec![here.0.join("folder")];
    #[cfg(unix)]
    std::os::unix::fs::symlink(&note, here.0.join("file")).unwrap();
    // Windows allows these only for some users.
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&note, here.0.join("file"));
    #[cfg(unix)]
    let made = std::io::Result::Ok(());
    if made.is_ok() {
        links.push(here.0.join("file"));
    }
    let pair = Pair::new(Shelf::default());
    pair.session.put_files(links.clone(), "/tmp".into());
    assert_eq!(pair.end().1.as_deref(), Some("Links cannot be copied."));
    links.push(here.0.join("T"));
    pair.session.put_files(links, "/tmp".into());
    assert_eq!(pair.end().1.as_deref(), Some("Links were left out."));
    let files = pair.close().files;
    let names: Vec<_> = files.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(names, ["/tmp/T/", "/tmp/T/a.txt"]);
}

#[test]
fn a_name_from_the_mac_cannot_leave_the_folder() {
    let here = Folder::new("names");
    let mut shelf = shelf(&[
        ("/T/", b""),
        ("/T/up", b"1"),
        ("/T/stream", b"2"),
        ("/T/device", b"3"),
        ("/T/case", b"4"),
        ("/T/CASE", b"5"),
        ("/T/back", b"6"),
    ]);
    shelf.names = [
        ("up", ".."),
        ("stream", "a.txt:hidden"),
        ("device", "nul.txt"),
        ("back", "..\\..\\evil.txt"),
    ]
    .map(|(name, sent)| (name.into(), sent.into()))
    .into();
    let pair = Pair::new(shelf);
    pair.session.get_files(vec!["/T".into()], here.0.clone());
    assert_eq!(pair.end().1, None);
    pair.close();
    let names: Vec<_> = here.all().into_iter().map(|(name, _)| name).collect();
    let twice = if cfg!(windows) {
        ["T/CASE (2)", "T/case"]
    } else {
        ["T/CASE", "T/case"]
    };
    let mut wanted = vec![
        "T/",
        "T/_",
        "T/_nul.txt",
        "T/a.txt_hidden",
        "T/.._.._evil.txt",
    ];
    wanted.extend(twice);
    wanted.sort_unstable();
    assert_eq!(names, wanted);
}

#[test]
fn a_copy_that_is_stopped_or_breaks_leaves_nothing_unfinished_here() {
    let here = Folder::new("stop");
    let mut slow = shelf(&[("/T/film", &noise(3_000_000)), ("/T/short", b"abc")]);
    slow.slow = Duration::from_millis(20);
    let pair = Pair::new(slow);
    pair.session
        .get_files(vec!["/T/film".into()], here.0.clone());
    let (job, done, total) = pair.until(|event| match event {
        Event::Files(Files::Moved { job, done, total }) if *done > 0 => Some((*job, *done, *total)),
        _ => None,
    });
    assert!(done < total && total == 3_000_000, "{done} of {total}");
    pair.session.stop_copy(job);
    assert_eq!(pair.end(), (None, Some("It was stopped.".into())));
    // The next one works.
    pair.session
        .get_files(vec!["/T/short".into()], here.0.clone());
    assert_eq!(pair.end().1, None);
    // One is under way as the session ends.
    pair.session
        .get_files(vec!["/T/film".into()], here.0.clone());
    pair.until(|event| match event {
        Event::Files(Files::Moved { done, .. }) if *done > 0 => Some(()),
        _ => None,
    });
    assert_eq!(pair.close().stops.len(), 2);
    // It is tidied up on another thread, which closing does not wait for long.
    let until = Instant::now() + PATIENCE;
    let unfinished = here.0.join("Farpane is copying");
    while unfinished.exists() && Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(here.all(), [("short".into(), b"abc".to_vec())]);

    let mut short = shelf(&[("/T/film", b"abc")]);
    short.missing = 1;
    let pair = Pair::new(short);
    pair.session
        .get_files(vec!["/T/film".into()], here.0.clone());
    assert_eq!(
        pair.end(),
        (None, Some("A file from the Mac did not come whole.".into()))
    );
    pair.session
        .get_files(vec!["/T/gone".into()], here.0.clone());
    assert_eq!(
        pair.end(),
        (None, Some("It is not on the Mac any more.".into()))
    );
    pair.close();
    assert_eq!(here.all(), [("short".into(), b"abc".to_vec())]);
}

#[test]
fn the_reason_why_the_mac_saves_nothing_is_told() {
    let here = Folder::new("full");
    let path = here.write("a.bin", &noise(100_000));
    for (status, wanted) in [
        (-34, "The Mac's disk is full."),
        (-5000, "The Mac does not allow saving there."),
        (-36, "The Mac could not save it (error -36)."),
    ] {
        let pair = Pair::new(Shelf {
            status,
            ..Shelf::default()
        });
        pair.session.put_files(vec![path.clone()], "/tmp".into());
        assert_eq!(pair.end(), (None, Some(wanted.into())));
        pair.close();
    }
    // What is gone here is told too, and the rest is copied.
    let pair = Pair::new(Shelf::default());
    let gone = here.0.join("gone.txt");
    pair.session
        .put_files(vec![gone.clone(), path], "/tmp".into());
    let why = "One file could not be read.";
    assert_eq!(pair.end().1.as_deref(), Some(why));
    pair.session.put_files(vec![gone], "/tmp".into());
    assert_eq!(
        pair.end().1.as_deref(),
        Some("The files could not be read.")
    );
    pair.close();
}

#[cfg(windows)]
#[test]
fn a_file_that_another_program_holds_is_left_out() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let here = Folder::new("held");
    here.write("T/a.txt", b"a");
    let held = here.write("T/held.txt", b"held");
    let mut alone = fs::OpenOptions::new();
    let _alone = alone.read(true).share_mode(0).open(held).unwrap();
    let pair = Pair::new(Shelf::default());
    pair.session
        .put_files(vec![here.0.join("T")], "/tmp".into());
    let why = "One file could not be read.";
    assert_eq!(pair.end().1.as_deref(), Some(why));
    let files = pair.close().files;
    let names: Vec<_> = files.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(names, ["/tmp/T/", "/tmp/T/a.txt"]);
}

#[test]
fn nothing_is_copied_while_the_user_only_watches() {
    let here = Folder::new("watch");
    let path = here.write("a.txt", b"a");
    let mut shelf = shelf(&[("/T/a", b"a")]);
    shelf.dragged = vec![vec!["/T/a".into()]];
    let options = Options {
        watching: true,
        ..Mode::FullQuality.into()
    };
    let pair = Pair::with(shelf, options);
    pair.session.drag_files(vec!["a.txt".into()], (5, 6));
    pair.session.drop_files(vec![path], (5, 6));
    let why = "Files can be copied only while you control the Mac.";
    assert_eq!(pair.files(), Files::Refused(why.into()));
    pair.press((5, 5));
    pair.session.input(Input::Move(9, 9));
    pair.session.take_files(here.0.clone(), (9, 9));
    pair.session.get_files(vec!["/T/a".into()], here.0.clone());
    thread::sleep(Duration::from_millis(300));
    let seen = pair.close();
    assert_eq!((seen.drags.len(), seen.done.len()), (0, 0));
    assert_eq!(here.all().len(), 1);
}
