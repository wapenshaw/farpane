//! What becomes of passwords when the file with the saved Macs or the place for passwords
//! fails, or Farpane ends in between. None of the passwords is real.

use gpui::TestAppContext;

use super::passwords::Pending;
use super::tests::{A, B, Farpane, Trouble, wait};
use super::*;
use crate::vault::{Hold, Kept};

const OLD: &str = "made-up old";
const NEW: &str = "made-up new";

/// What the user does. The first three begin with the password `OLD` kept for `try-a`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    Delete,
    DoNotRemember,
    /// Sign in with `NEW`, as the Mac has another password by now.
    SignIn,
    /// Sign in with `NEW` on a Mac that is not in the list yet.
    FirstSignIn,
}

const NEWCOMER: &str = "try-new";

impl Act {
    const ALL: [Self; 4] = [
        Self::Delete,
        Self::DoNotRemember,
        Self::SignIn,
        Self::FirstSignIn,
    ];

    fn id(self) -> &'static str {
        if self == Self::FirstSignIn {
            NEWCOMER
        } else {
            A
        }
    }

    fn run(self, farpane: &Farpane, cx: &mut TestAppContext) {
        match self {
            Self::Delete => farpane.delete(A, cx),
            Self::DoNotRemember => farpane.remember(A, false, cx),
            Self::SignIn => drop(farpane.keep(A, NEW, cx)),
            Self::FirstSignIn => {
                let new = newcomer();
                farpane
                    .running
                    .update(cx, |running, cx| running.add(new, cx));
                drop(farpane.keep(NEWCOMER, NEW, cx));
            }
        }
        wait(SAVE_AFTER * 2, cx);
    }
}

fn newcomer() -> Mac {
    Mac {
        id: NEWCOMER.into(),
        address: "127.0.0.1:3".into(),
        user: "alex".into(),
        remember: true,
        ..Mac::default()
    }
}

impl Farpane {
    /// Both Macs have the password `OLD`, and all is well.
    fn with_passwords(cx: &mut TestAppContext) -> Self {
        let farpane = Self::start(cx);
        for id in [A, B] {
            farpane.remember(id, true, cx);
            farpane.keep(id, OLD, cx).unwrap();
        }
        wait(SAVE_AFTER * 2, cx);
        farpane.disk.steps.done.take();
        farpane
    }

    fn remember(&self, id: &str, remember: bool, cx: &mut TestAppContext) {
        self.running
            .update(cx, |running, cx| running.set_remember(id, remember, cx));
        cx.run_until_parked();
    }

    fn keep(&self, id: &str, password: &str, cx: &mut TestAppContext) -> Result<(), String> {
        let mac = self.known(id, cx).unwrap();
        self.keep_late(&mac, password, cx)
    }

    /// The same for a Mac as it was when the user signed in.
    fn keep_late(&self, mac: &Mac, password: &str, cx: &mut TestAppContext) -> Result<(), String> {
        let done = self.ask_to_keep_late(mac, password, cx);
        done.try_recv().expect("the keeper has answered")
    }

    fn retry(&self, cx: &mut TestAppContext) {
        self.running.update(cx, Running::forget_again);
        cx.run_until_parked();
    }

    /// What this Mac would be signed in with, if anything.
    fn password(&self, mac: &Mac, cx: &mut TestAppContext) -> Option<String> {
        let kept = self.ask_for_late(mac, cx);
        match kept.try_recv().expect("the keeper has answered").unwrap() {
            Kept::Password(password) => Some(password.to_string()),
            Kept::Nothing | Kept::Unbound => None,
        }
    }

    /// Whether that is this password. A test that fails must not print one.
    fn signs_in_with(&self, id: &str, password: Option<&str>, cx: &mut TestAppContext) -> bool {
        let mac = self.known(id, cx).unwrap();
        self.password(&mac, cx).as_deref() == password
    }

    /// Whether anything is kept under this ID, for whatever address.
    fn has_secret(&self, id: &str) -> bool {
        self.keeper.all.borrow().keys().any(|entry| entry.id == id)
    }

    fn done(&self) -> Vec<&'static str> {
        self.disk.steps.done.take()
    }

    fn problem(&self, cx: &TestAppContext) -> Option<(String, bool)> {
        self.running.read_with(cx, |running, _| {
            let (why, can_retry) = running.forget_problem()?;
            Some((why.to_string(), can_retry))
        })
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.folder.0.join("macs.json")).unwrap()
    }
}

/// The order that everything below relies on: the file first, then the password, and then
/// the file without the note.
#[gpui::test]
fn the_file_comes_before_the_password(cx: &mut TestAppContext) {
    for (act, steps) in [
        (Act::Delete, &["file", "forget", "file"][..]),
        (Act::DoNotRemember, &["file", "forget", "file"]),
        (Act::SignIn, &["keep"]),
        (Act::FirstSignIn, &["file", "keep"]),
    ] {
        let farpane = Farpane::with_passwords(cx);
        act.run(&farpane, cx);
        assert_eq!(farpane.done(), steps, "{act:?}");
        assert!(!farpane.file().contains("made-up"), "{act:?}");
        assert!(!farpane.is_unsaved(cx), "{act:?}");
        assert_eq!(farpane.problem(cx), None, "{act:?}");
    }
}

/// Farpane ends after each of the steps, and starts again with what is there by then.
#[gpui::test]
fn farpane_may_end_after_any_step(cx: &mut TestAppContext) {
    for act in Act::ALL {
        for steps in 0..4 {
            let mut farpane = Farpane::with_passwords(cx);
            farpane.disk.steps.left.set(Some(steps));
            act.run(&farpane, cx);
            farpane.again(cx);
            wait(SAVE_AFTER * 2, cx);

            let when = format!("{act:?}, ended after {steps}");
            let id = act.id();
            let mac = farpane.saved(id);
            let password = mac.as_ref().and_then(|mac| farpane.password(mac, cx));
            // A password never stays behind without a Mac that wants it.
            let wants = mac.as_ref().is_some_and(|mac| mac.remember);
            assert!(wants || !farpane.has_secret(id), "{when}");
            // After the first step the user's wish is in the file, and holds.
            match act {
                Act::Delete => assert_eq!(mac.is_none(), steps > 0, "{when}"),
                Act::DoNotRemember => assert_eq!(wants, steps == 0, "{when}"),
                Act::SignIn => {
                    let expected = if steps == 0 { OLD } else { NEW };
                    assert!(password.as_deref() == Some(expected), "{when}");
                }
                Act::FirstSignIn => {
                    assert_eq!(mac.is_some(), steps > 0, "{when}");
                    assert_eq!(password.is_some(), steps > 1, "{when}");
                }
            }
            // Nothing is left to do, and the other Mac never notices.
            let noted = farpane
                .running
                .read_with(cx, |it, _| it.store.noted().len());
            assert_eq!((noted, farpane.is_unsaved(cx)), (0, false), "{when}");
            let b = farpane.saved(B).unwrap();
            assert!(farpane.password(&b, cx).as_deref() == Some(OLD), "{when}");
        }
    }
}

/// 1. A first sign-in, and the file cannot be written.
#[gpui::test]
fn no_password_is_kept_for_a_mac_that_is_not_saved(cx: &mut TestAppContext) {
    let mut farpane = Farpane::with_passwords(cx);
    farpane.disk.trouble.set(Trouble::Write);
    Act::FirstSignIn.run(&farpane, cx);
    let why = farpane.keep(NEWCOMER, NEW, cx).unwrap_err();
    assert!(why.contains("password is not saved"), "{why}");
    assert!(!farpane.has_secret(NEWCOMER) && farpane.is_unsaved(cx));

    // The Mac can be used, and is saved without another sign-in once that works.
    farpane.disk.trouble.set(Trouble::None);
    farpane.running.update(cx, |running, _| running.save_now());
    assert!(farpane.saved(NEWCOMER).is_some() && !farpane.is_unsaved(cx));
    farpane.again(cx);
    assert!(farpane.signs_in_with(NEWCOMER, None, cx));
    farpane.keep(NEWCOMER, NEW, cx).unwrap();
    assert!(farpane.signs_in_with(NEWCOMER, Some(NEW), cx));
}

/// 2. The password cannot be kept. The next sign-in asks for it, and does not send the one
/// that the Mac had before.
#[gpui::test]
fn a_password_that_cannot_be_kept_is_asked_for_again(cx: &mut TestAppContext) {
    let mut farpane = Farpane::with_passwords(cx);
    farpane.keeper.cannot_write.set(true);
    let why = farpane.keep(A, NEW, cx).unwrap_err();
    assert!(why.contains("could not be saved in "), "{why}");
    assert!(why.contains(crate::vault::KEEPER_NAME), "{why}");
    assert!(!why.contains("made-up new"), "{why}");
    farpane.again(cx);
    let mac = farpane.saved(A).unwrap();
    assert!(mac.remember && farpane.password(&mac, cx).is_none());

    // The same password as before is still right, and is not written again.
    farpane.keep(B, OLD, cx).unwrap();
    let b = farpane.saved(B).unwrap();
    assert!(farpane.password(&b, cx).as_deref() == Some(OLD));
}

/// The Mac has another password by now, and the file with the saved Macs cannot be written.
/// The new one takes the place of the old one all the same, as its Mac is in the file.
#[gpui::test]
fn an_accepted_password_replaces_the_old_one_without_the_file(cx: &mut TestAppContext) {
    for trouble in [Trouble::Write, Trouble::Replace] {
        for tries_again in [true, false] {
            let mut farpane = Farpane::with_passwords(cx);
            farpane.disk.trouble.set(trouble);
            farpane.rename(A, "Studio", cx);
            farpane.keep(A, NEW, cx).unwrap();
            assert!(farpane.is_unsaved(cx));
            assert!(farpane.signs_in_with(A, Some(NEW), cx));

            // Only the file is written again, and nobody types anything for it.
            farpane.done();
            farpane.disk.trouble.set(Trouble::None);
            if tries_again {
                farpane.running.update(cx, |running, _| running.save_now());
                assert_eq!(farpane.done(), ["file"]);
            }
            farpane.again(cx);
            let name = if tries_again { "Studio" } else { A };
            assert_eq!(farpane.known(A, cx).unwrap().name, name);
            assert!(farpane.signs_in_with(A, Some(NEW), cx));
            assert!(farpane.signs_in_with(B, Some(OLD), cx));
            assert!(!farpane.file().contains("made-up"));
        }
    }
}

/// The same, and the new password cannot be kept either. The old one goes, so the next
/// sign-in asks. Also if nobody can say whether there is an old one.
#[gpui::test]
fn an_old_password_is_not_used_again_whatever_fails(cx: &mut TestAppContext) {
    for cannot_read in [false, true] {
        let mut farpane = Farpane::with_passwords(cx);
        farpane.disk.trouble.set(Trouble::Replace);
        farpane.rename(A, "Studio", cx);
        farpane.keeper.cannot_read.set(cannot_read);
        farpane.keeper.cannot_write.set(!cannot_read);
        let why = farpane.keep(A, NEW, cx).unwrap_err();
        assert!(!why.contains("made-up"));
        farpane.keeper.cannot_read.set(false);
        assert!(farpane.signs_in_with(A, None, cx) && !farpane.has_secret(A));
        farpane.again(cx);
        assert!(farpane.signs_in_with(A, None, cx));
        assert!(farpane.signs_in_with(B, Some(OLD), cx));
    }
}

/// Nothing works at all. The old password stays where it is, but is not used, and the user
/// is told. Once the file can be written, that also holds for the next start.
#[gpui::test]
fn an_old_password_that_cannot_go_is_noted_as_soon_as_possible(cx: &mut TestAppContext) {
    for is_written in [true, false] {
        let mut farpane = Farpane::with_passwords(cx);
        farpane.disk.trouble.set(Trouble::Write);
        farpane.rename(A, "Studio", cx);
        farpane.keeper.cannot_write.set(true);
        farpane.keeper.cannot_delete.set(true);
        farpane.keep(A, NEW, cx).unwrap_err();
        assert!(farpane.has_secret(A) && farpane.signs_in_with(A, None, cx));
        assert!(
            farpane
                .problem(cx)
                .unwrap()
                .0
                .contains("password of Studio")
        );
        // So the last window asks before it closes.
        assert!(farpane.is_unsaved(cx));
        if is_written {
            farpane.disk.trouble.set(Trouble::None);
            farpane.running.update(cx, |running, _| running.save_now());
            assert!(!farpane.is_unsaved(cx) && !farpane.file().contains("made-up"));
            assert_eq!(farpane.noted_in_file(), serde_json::json!([A]));
        }
        farpane.again(cx);
        assert!(farpane.has_secret(A));
        // If both fail until Farpane ends, there is no place that could say so. `docs/SPEC.md`
        // has this limit.
        let next = if is_written { None } else { Some(OLD) };
        assert!(farpane.signs_in_with(A, next, cx));
        assert!(farpane.signs_in_with(B, Some(OLD), cx));
        if is_written {
            farpane.disk.trouble.set(Trouble::None);
            farpane.keeper.cannot_delete.set(false);
            farpane.again(cx);
            wait(SAVE_AFTER * 2, cx);
            assert_eq!(farpane.noted_in_file(), serde_json::json!([]));
            assert!(!farpane.has_secret(A) && farpane.has_secret(B));
        }
    }
}

/// The address or the user was changed, and the file does not have that yet. Then the
/// password in it is for the old ones, and stays what it is for them.
#[gpui::test]
fn another_login_waits_for_the_file(cx: &mut TestAppContext) {
    let edits: [fn(&mut Mac); 2] = [
        |mac| mac.address = "127.0.0.1:9".into(),
        |mac| mac.user = "sam".into(),
    ];
    for edit in edits {
        let mut farpane = Farpane::with_passwords(cx);
        let before = farpane.known(A, cx).unwrap();
        farpane.disk.trouble.set(Trouble::Replace);
        farpane
            .running
            .update(cx, |running, cx| running.change(A, edit, cx));
        farpane.done();
        let why = farpane.keep(A, NEW, cx).unwrap_err();
        assert!(why.contains("password is not saved"), "{why}");
        assert!(farpane.done().is_empty() && farpane.signs_in_with(A, None, cx));

        // An answer that comes late from the old address says that its password is wrong.
        // The new one is not kept, as the user has left there.
        let late = farpane.keep_late(&before, NEW, cx);
        assert_eq!(late, Ok(()));
        assert!(!farpane.has_secret(A));
        farpane.again(cx);
        assert_eq!(farpane.known(A, cx).unwrap(), before);
        assert!(farpane.signs_in_with(A, None, cx));
    }
}

/// 3. The password is kept, and what changes after that cannot be saved.
#[gpui::test]
fn a_kept_password_is_only_for_the_address_and_user_it_was_accepted_at(cx: &mut TestAppContext) {
    let mut farpane = Farpane::with_passwords(cx);
    farpane.keep(A, NEW, cx).unwrap();
    farpane.disk.trouble.set(Trouble::Replace);
    let old = farpane.known(A, cx).unwrap();
    let edits: [fn(&mut Mac); 2] = [
        |mac| mac.address = "127.0.0.1:9".into(),
        |mac| mac.user = "sam".into(),
    ];
    for edit in edits {
        let running = &farpane.running;
        running.update(cx, |running, cx| running.change(A, edit, cx));
        wait(SAVE_AFTER * 2, cx);
        let edited = farpane.known(A, cx).unwrap();
        assert!(farpane.password(&edited, cx).is_none());
        let running = &farpane.running;
        running.update(cx, |running, cx| {
            running.change(A, |mac| mac.clone_from(&old), cx)
        });
    }
    let named = |mac: &mut Mac| mac.name = "Another name".into();
    farpane
        .running
        .update(cx, |running, cx| running.change(A, named, cx));
    wait(SAVE_AFTER * 2, cx);
    assert!(farpane.is_unsaved(cx));
    let before = farpane.done();
    farpane.disk.trouble.set(Trouble::None);
    farpane.running.update(cx, |running, _| running.save_now());
    // Only the file had to be written again, and nobody signs in for it.
    assert_eq!(
        (before.last(), farpane.done()),
        (Some(&"keep"), vec!["file"])
    );
    farpane.again(cx);
    let mac = farpane.saved(A).unwrap();
    assert_eq!(mac.name, "Another name");
    assert!(farpane.password(&mac, cx).as_deref() == Some(NEW));
}

/// 4. Remember is turned off, and the file cannot be written.
#[gpui::test]
fn a_password_that_is_not_wanted_is_gone_whatever_the_file_does(cx: &mut TestAppContext) {
    let mut farpane = Farpane::with_passwords(cx);
    farpane.disk.trouble.set(Trouble::Write);
    farpane.remember(A, false, cx);
    assert!(!farpane.has_secret(A) && farpane.is_unsaved(cx));
    for trouble in [Trouble::Replace, Trouble::None] {
        farpane.disk.trouble.set(trouble);
        farpane.running.update(cx, |running, _| running.save_now());
        assert!(!farpane.has_secret(A), "another try must not bring it back");
    }
    farpane.again(cx);
    assert!(!farpane.saved(A).unwrap().remember && !farpane.has_secret(A));
}

/// 5. A Mac is deleted, and its password cannot be.
#[gpui::test]
fn a_password_that_could_not_be_deleted_is_tried_again(cx: &mut TestAppContext) {
    let mut farpane = Farpane::with_passwords(cx);
    farpane.keeper.cannot_delete.set(true);
    farpane.delete(A, cx);
    for _ in 0..2 {
        assert_eq!(farpane.problem(cx), stays("password of a deleted Mac"));
        assert_eq!(farpane.saved(A), None);
        assert!(farpane.has_secret(A));
        assert_eq!(Store::load(farpane.folder.0.clone()).0.noted(), [A]);
        farpane.retry(cx);
        assert!(farpane.problem(cx).is_some(), "it still cannot be deleted");
        farpane.again(cx);
    }
    farpane.keeper.cannot_delete.set(false);
    farpane.retry(cx);
    wait(SAVE_AFTER * 2, cx);
    assert_eq!(farpane.problem(cx), None);
    assert!(!farpane.has_secret(A) && farpane.has_secret(B));
    assert!(Store::load(farpane.folder.0.clone()).0.noted().is_empty());
}

/// The same for a Mac that stays, whose password would count again otherwise.
#[gpui::test]
fn a_password_that_should_be_gone_is_never_used(cx: &mut TestAppContext) {
    let mut farpane = Farpane::with_passwords(cx);
    farpane.keeper.cannot_delete.set(true);
    farpane.remember(A, false, cx);
    farpane.remember(A, true, cx);
    wait(SAVE_AFTER * 2, cx);
    for _ in 0..2 {
        let mac = farpane.known(A, cx).unwrap();
        assert!(mac.remember && farpane.has_secret(A));
        assert!(farpane.password(&mac, cx).is_none());
        assert!(farpane.problem(cx).unwrap().0.contains("password of try-a"));
        farpane.again(cx);
    }
    // Trying again is safe after the Mac got another address and user, and back.
    let before = farpane.known(A, cx).unwrap();
    let moved = |mac: &mut Mac| (mac.address, mac.user) = ("127.0.0.1:9".into(), "sam".into());
    farpane
        .running
        .update(cx, |running, cx| running.change(A, moved, cx));
    farpane.retry(cx);
    let moved = farpane.known(A, cx).unwrap();
    assert!(farpane.password(&moved, cx).is_none());
    let back = |mac: &mut Mac| mac.clone_from(&before);
    farpane
        .running
        .update(cx, |running, cx| running.change(A, back, cx));
    farpane.retry(cx);
    assert!(
        farpane.password(&before, cx).is_none(),
        "it is still to be deleted"
    );
    assert!(farpane.has_secret(A) && farpane.problem(cx).is_some());
    // One that the Mac accepted by then takes its place, and stays.
    farpane.keep(A, NEW, cx).unwrap();
    wait(SAVE_AFTER * 2, cx);
    farpane.keeper.cannot_delete.set(false);
    farpane.again(cx);
    let mac = farpane.saved(A).unwrap();
    let noted = farpane.running.read_with(cx, |it, _| it.store.is_noted(A));
    assert!(!noted, "nothing is left to delete");
    assert!(farpane.password(&mac, cx).as_deref() == Some(NEW));
}

/// What the user reads about one password that could not be deleted, or about several.
fn stays(whose: &str) -> Option<(String, bool)> {
    let keeper = crate::vault::KEEPER_NAME;
    let text = format!("The {whose} could not be deleted in {keeper}: made up");
    Some((text, true))
}

/// Something else that goes well says nothing about the password that is still there. The
/// other Mac is deleted, is not to keep its password, or has a new one.
#[gpui::test]
fn another_mac_does_not_hide_a_password_that_is_still_there(cx: &mut TestAppContext) {
    type Action = fn(&Farpane, &mut TestAppContext);
    let actions: [(&str, Action, bool); 3] = [
        ("delete", |f, cx| f.delete(B, cx), false),
        ("forget", |f, cx| f.remember(B, false, cx), false),
        ("replace", |f, cx| f.keep(B, NEW, cx).unwrap(), true),
    ];
    for (which, other, keeps_b) in actions {
        for is_first in [true, false] {
            for starts_again in [true, false] {
                let when = format!("{which}, first: {is_first}, again: {starts_again}");
                let mut farpane = Farpane::with_passwords(cx);
                farpane.keeper.stuck.replace(vec![A]);
                if is_first {
                    farpane.delete(A, cx);
                    other(&farpane, cx);
                } else {
                    other(&farpane, cx);
                    farpane.delete(A, cx);
                }
                assert_eq!(
                    farpane.problem(cx),
                    stays("password of a deleted Mac"),
                    "{when}"
                );
                assert!(farpane.has_secret(A), "{when}");
                assert_eq!(farpane.has_secret(B), keeps_b, "{when}");
                if starts_again {
                    farpane.again(cx);
                    assert_eq!(farpane.problem(cx), stays("password of a deleted Mac"));
                }
                farpane.keeper.stuck.take();
                farpane.retry(cx);
                wait(SAVE_AFTER * 2, cx);
                assert_eq!(farpane.problem(cx), None, "{when}");
                assert!(
                    !farpane.has_secret(A)
                        && Store::load(farpane.folder.0.clone()).0.noted().is_empty(),
                    "{when}"
                );
            }
        }
    }
}

/// Two are still there, and then one of them goes.
#[gpui::test]
fn each_password_that_is_still_there_is_told_until_it_is_gone(cx: &mut TestAppContext) {
    for starts_again in [true, false] {
        let mut farpane = Farpane::with_passwords(cx);
        farpane.keeper.stuck.replace(vec![A, B]);
        farpane.delete(A, cx);
        farpane.remember(B, false, cx);
        assert_eq!(farpane.problem(cx), stays("passwords of 2 Macs"));
        // The same one once more is no other.
        farpane.remember(B, false, cx);
        assert_eq!(farpane.problem(cx), stays("passwords of 2 Macs"));

        for (stuck, expected) in [
            (vec![A, B], stays("passwords of 2 Macs")),
            (vec![B], stays("password of try-b")),
            (vec![], None),
        ] {
            farpane.keeper.stuck.replace(stuck.clone());
            farpane.retry(cx);
            wait(SAVE_AFTER * 2, cx);
            assert_eq!(farpane.problem(cx), expected);
            if starts_again {
                farpane.again(cx);
                assert_eq!(farpane.problem(cx), expected);
            }
            for id in [A, B] {
                assert_eq!(farpane.has_secret(id), stuck.contains(&id));
            }
        }
    }
}

/// A new password takes the place of one that could not be deleted, and of no other.
#[gpui::test]
fn a_new_password_ends_only_its_own_problem(cx: &mut TestAppContext) {
    let farpane = Farpane::with_passwords(cx);
    farpane.keeper.stuck.replace(vec![A, B]);
    for id in [A, B] {
        farpane.remember(id, false, cx);
        farpane.remember(id, true, cx);
    }
    assert_eq!(farpane.problem(cx), stays("passwords of 2 Macs"));
    farpane.keep(B, NEW, cx).unwrap();
    assert_eq!(farpane.problem(cx), stays("password of try-a"));
    farpane.keep(A, NEW, cx).unwrap();
    assert_eq!(farpane.problem(cx), None);
    for id in [A, B] {
        assert!(farpane.signs_in_with(id, Some(NEW), cx));
    }
}

/// 6. A Mac is deleted with its password, and the file cannot be written.
#[gpui::test]
fn a_mac_that_could_not_be_deleted_comes_back_without_its_password(cx: &mut TestAppContext) {
    for tries_again in [true, false] {
        let mut farpane = Farpane::with_passwords(cx);
        farpane.disk.trouble.set(Trouble::Replace);
        farpane.delete(A, cx);
        let why = farpane
            .running
            .read_with(cx, |it, _| it.save_problem().unwrap().0.to_string());
        assert!(
            why.ends_with("Until they are, try-a is not deleted."),
            "{why}"
        );
        // Nothing tries again by itself, also not to take the note out.
        let writes = farpane.disk.writes.get();
        wait(SAVE_AFTER * 2, cx);
        assert_eq!(farpane.disk.writes.get(), writes);
        assert!(farpane.known(A, cx).is_none() && !farpane.has_secret(A));
        farpane.disk.trouble.set(Trouble::None);
        if tries_again {
            farpane.running.update(cx, |running, _| running.save_now());
        }
        farpane.again(cx);
        assert_eq!(farpane.saved(A).is_none(), tries_again);
        let noted = farpane
            .running
            .read_with(cx, |it, _| it.store.noted().len());
        assert_eq!(noted, 0);
        assert!(!farpane.has_secret(A));
    }
}

#[gpui::test]
fn late_acceptance_during_a_vault_read_failure(cx: &mut TestAppContext) {
    let mut farpane = Farpane::with_passwords(cx);
    let mac = farpane.known(A, cx).unwrap();
    let mut other = farpane.known(B, cx).unwrap();
    other.user = "different".into();
    farpane.keeper.cannot_read.set(true);
    for login in [mac, other] {
        farpane.running.update(cx, |running, cx| {
            running.drop_password(&login, NEW, true, cx)
        });
        cx.run_until_parked();
    }
    farpane.keeper.cannot_read.set(false);
    farpane.again(cx);
    assert!(farpane.signs_in_with(A, None, cx));
    assert!(farpane.signs_in_with(B, Some(OLD), cx));
}

/// 7. The answer comes late: the Mac was deleted, or its password is not wanted any more.
#[gpui::test]
fn a_late_answer_keeps_no_password(cx: &mut TestAppContext) {
    let farpane = Farpane::with_passwords(cx);
    let asked = [A, B].map(|id| farpane.known(id, cx).unwrap());
    farpane.delete(A, cx);
    farpane.remember(B, false, cx);
    for mac in asked {
        farpane.keep_late(&mac, NEW, cx).unwrap();
        assert!(!farpane.has_secret(&mac.id), "{}", mac.id);
    }
}

/// Settings that are not this Farpane's to change, and the passwords that belong to them.
#[gpui::test]
fn what_belongs_to_a_newer_farpane_stays_as_it_is(cx: &mut TestAppContext) {
    for newer in [true, false] {
        let mut farpane = Farpane::with_passwords(cx);
        let file = farpane.folder.0.join("macs.json");
        let text = match newer {
            true => {
                let mut whole: serde_json::Value = serde_json::from_str(&farpane.file()).unwrap();
                whole["version"] = 1_000_000.into();
                whole["toForget"] = serde_json::json!([B]);
                whole.to_string()
            }
            // It cannot be copied either, as something is in the way.
            false => {
                std::fs::create_dir(farpane.folder.0.join("macs.damaged.json")).unwrap();
                "not settings at all".into()
            }
        };
        std::fs::write(&file, &text).unwrap();
        let secrets = farpane.keeper.all.borrow().clone();
        farpane.done();
        farpane.again(cx);
        let closed = farpane.running.read_with(cx, |it, _| it.store.closed());
        assert!(closed.is_some(), "newer: {newer}");
        assert_eq!(farpane.problem(cx), None, "nobody asked for anything");

        farpane
            .running
            .update(cx, |running, cx| running.add(newcomer(), cx));
        let why = farpane.keep(NEWCOMER, NEW, cx).unwrap_err();
        assert!(
            why.contains("Farpane saved your Macs") || why.contains("could be read"),
            "{why}"
        );
        if newer {
            // The Mac has another password by now. The old one stays for the newer Farpane,
            // and this one asks until it ends.
            assert!(farpane.signs_in_with(A, Some(OLD), cx));
            farpane.keep(A, NEW, cx).unwrap_err();
            assert!(farpane.signs_in_with(A, None, cx));
        }
        farpane.remember(NEWCOMER, false, cx);
        farpane.delete(A, cx);
        wait(SAVE_AFTER * 2, cx);
        let (_, can_retry) = farpane.problem(cx).unwrap();
        assert!(!can_retry, "another try would change nothing");
        assert!(farpane.done().is_empty(), "newer: {newer}");
        assert_eq!(farpane.file(), text);
        assert!(*farpane.keeper.all.borrow() == secrets, "newer: {newer}");
        assert!(!farpane.is_unsaved(cx), "nothing to ask about at the end");
    }
}

// What follows holds the keeper, as a locked keyring does, and says when each call is made.

impl Farpane {
    fn hold(&self, cx: &TestAppContext) -> Hold {
        self.running.read_with(cx, |it, _| it.hold_passwords())
    }

    /// Ask to keep this password, without waiting for that.
    fn ask_to_keep(
        &self,
        id: &str,
        password: &str,
        cx: &mut TestAppContext,
    ) -> Pending<Result<(), String>> {
        self.ask_to_keep_late(&self.known(id, cx).unwrap(), password, cx)
    }

    fn ask_to_keep_late(
        &self,
        mac: &Mac,
        password: &str,
        cx: &mut TestAppContext,
    ) -> Pending<Result<(), String>> {
        let done = self.running.update(cx, |running, cx| {
            running.keep_password(mac, password, true, cx)
        });
        cx.run_until_parked();
        done
    }

    fn ask_for(&self, id: &str, cx: &mut TestAppContext) -> Pending<vault::Result<Kept>> {
        self.ask_for_late(&self.known(id, cx).unwrap(), cx)
    }

    fn ask_for_late(&self, mac: &Mac, cx: &mut TestAppContext) -> Pending<vault::Result<Kept>> {
        let read = self
            .running
            .update(cx, |running, cx| running.password(mac, cx));
        cx.run_until_parked();
        read
    }

    /// The IDs that the file says are to be deleted.
    fn noted_in_file(&self) -> serde_json::Value {
        let file: serde_json::Value = serde_json::from_str(&self.file()).unwrap();
        file["toForget"].clone()
    }

    /// The only Mac window that there is goes, with all well.
    fn end(&self, cx: &mut TestAppContext) {
        self.open(B, None, cx);
        let leaving = self.leave(B, true, cx);
        self.verdict(leaving, Some(true), cx);
    }
}

/// Let one call be made, and everything that follows from it.
fn release(hold: &Hold, cx: &mut TestAppContext) {
    hold.release();
    cx.run_until_parked();
}

fn is(read: &Pending<vault::Result<Kept>>, password: &str) -> bool {
    matches!(read.try_recv(), Ok(Ok(Kept::Password(kept))) if *kept == password)
}

#[gpui::test]
fn the_keeper_is_asked_for_one_thing_at_a_time_and_in_order(cx: &mut TestAppContext) {
    let farpane = Farpane::with_passwords(cx);
    let hold = farpane.hold(cx);
    hold.hold();
    let a = farpane.ask_to_keep(A, NEW, cx);
    let b = farpane.ask_to_keep(B, NEW, cx);
    let read = farpane.ask_for(A, cx);
    // Whether there is one already, then the write, for each of them in turn.
    for _ in 0..2 {
        assert_eq!(hold.waiting(), 1);
        release(&hold, cx);
    }
    assert_eq!(a.try_recv(), Ok(Ok(())));
    assert!(b.try_recv().is_err() && read.try_recv().is_err());
    for _ in 0..2 {
        assert_eq!(hold.waiting(), 1);
        release(&hold, cx);
    }
    assert_eq!(b.try_recv(), Ok(Ok(())));
    release(&hold, cx);
    assert!(is(&read, NEW));
    assert_eq!(hold.waiting(), 0);
    assert_eq!(farpane.done(), ["keep", "keep"]);
}

#[gpui::test]
fn a_mac_deleted_while_its_password_is_written_keeps_the_note_until_it_is_gone(
    cx: &mut TestAppContext,
) {
    let farpane = Farpane::with_passwords(cx);
    let hold = farpane.hold(cx);
    hold.hold();
    let done = farpane.ask_to_keep(A, NEW, cx);
    release(&hold, cx);
    farpane.delete(A, cx);
    // The file has the note before anything is deleted.
    assert_eq!(farpane.noted_in_file(), serde_json::json!([A]));
    release(&hold, cx);
    assert_eq!(done.try_recv(), Ok(Ok(())));
    wait(SAVE_AFTER * 2, cx);
    assert_eq!(farpane.noted_in_file(), serde_json::json!([A]));
    assert!(farpane.has_secret(A));
    release(&hold, cx);
    wait(SAVE_AFTER * 2, cx);
    assert!(!farpane.has_secret(A) && farpane.has_secret(B));
    assert_eq!(farpane.noted_in_file(), serde_json::json!([]));
    assert_eq!(farpane.done(), ["file", "keep", "forget", "file"]);
}

#[gpui::test]
fn what_the_user_no_longer_wants_is_not_written_after_a_late_answer(cx: &mut TestAppContext) {
    for delete in [true, false] {
        let farpane = Farpane::with_passwords(cx);
        let hold = farpane.hold(cx);
        hold.hold();
        let done = farpane.ask_to_keep(A, NEW, cx);
        match delete {
            true => farpane.delete(A, cx),
            false => farpane.remember(A, false, cx),
        }
        while hold.waiting() > 0 {
            release(&hold, cx);
        }
        wait(SAVE_AFTER * 2, cx);
        assert_eq!(done.try_recv(), Ok(Ok(())));
        assert!(!farpane.has_secret(A), "delete: {delete}");
        assert!(!farpane.done().contains(&"keep"), "delete: {delete}");
        assert_eq!(farpane.noted_in_file(), serde_json::json!([]));
    }
}

#[gpui::test]
fn what_nobody_waits_for_is_not_read(cx: &mut TestAppContext) {
    let farpane = Farpane::with_passwords(cx);
    let hold = farpane.hold(cx);
    hold.hold();
    let first = farpane.ask_for(A, cx);
    let dropped = farpane.ask_for(B, cx);
    let last = farpane.ask_for(B, cx);
    drop(dropped);
    release(&hold, cx);
    assert!(is(&first, OLD));
    release(&hold, cx);
    assert!(is(&last, OLD));
    assert_eq!(hold.waiting(), 0);
}

/// The keeper never answers, and the last window closes. Farpane waits, but not without end,
/// and the next start does not send the password that the Mac does not take any more.
#[gpui::test]
fn a_keeper_that_never_answers_does_not_keep_farpane_from_ending(cx: &mut TestAppContext) {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Waits {
        NewPassword,
        SavedPassword,
        Delete,
    }
    for pending in [Waits::NewPassword, Waits::SavedPassword, Waits::Delete] {
        let mut farpane = Farpane::with_passwords(cx);
        let hold = farpane.hold(cx);
        hold.hold();
        match pending {
            Waits::NewPassword => drop(farpane.ask_to_keep(A, NEW, cx)),
            Waits::SavedPassword => {
                let mac = farpane.known(A, cx).unwrap();
                farpane.running.update(cx, |running, cx| {
                    drop(running.keep_password(&mac, OLD, false, cx));
                });
            }
            Waits::Delete => farpane.delete(A, cx),
        }
        farpane.end(cx);
        assert!(!farpane.is_done(), "{pending:?}");
        wait(KEPT_WITHIN - Duration::from_secs(1), cx);
        assert!(!farpane.is_done(), "{pending:?}");
        wait(Duration::from_secs(2), cx);
        assert_eq!(farpane.ends(), 1, "{pending:?}");
        let noted = match pending {
            Waits::SavedPassword => serde_json::json!([]),
            Waits::NewPassword | Waits::Delete => serde_json::json!([A]),
        };
        assert_eq!(farpane.noted_in_file(), noted, "{pending:?}");
        assert!(farpane.has_secret(A), "{pending:?}");

        farpane.again(cx);
        wait(SAVE_AFTER * 2, cx);
        let kept = pending == Waits::SavedPassword;
        assert_eq!(farpane.has_secret(A), kept, "{pending:?}");
        assert!(farpane.signs_in_with(B, Some(OLD), cx));
    }
}

#[gpui::test]
fn farpane_ends_as_soon_as_the_keeper_is_done(cx: &mut TestAppContext) {
    let farpane = Farpane::with_passwords(cx);
    let hold = farpane.hold(cx);
    hold.hold();
    let done = farpane.ask_to_keep(A, NEW, cx);
    farpane.end(cx);
    release(&hold, cx);
    assert!(!farpane.is_done(), "the write is still to come");
    release(&hold, cx);
    assert_eq!((done.try_recv(), farpane.ends()), (Ok(Ok(())), 1));
    // The wait that was begun finds nothing to give up.
    wait(KEPT_WITHIN * 2, cx);
    assert_eq!(farpane.ends(), 1);
    assert_eq!(farpane.noted_in_file(), serde_json::json!([]));
}

/// Windows shuts down, or the desktop ends the session, while a write waits.
#[gpui::test]
fn a_new_password_that_waits_as_farpane_is_ended_is_noted(cx: &mut TestAppContext) {
    let farpane = Farpane::with_passwords(cx);
    let hold = farpane.hold(cx);
    hold.hold();
    drop(farpane.ask_to_keep(A, NEW, cx));
    cx.update(|cx| cx.shutdown());
    assert_eq!(farpane.noted_in_file(), serde_json::json!([A]));
}
