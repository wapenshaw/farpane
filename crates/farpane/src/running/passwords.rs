//! Passwords and the file with the saved Macs are in two places, and either can fail or
//! Farpane can end between the two. So everything that touches both is here, in an order
//! that is safe to break off anywhere:
//!
//! - A password is kept only once the file says that its Mac is there and wants it kept. So
//!   none is left behind without a Mac. If one is there already for the same address and
//!   user, the new one takes its place whatever the file does, as that leaves behind no
//!   more than there was.
//! - The Mac has another password by then, so the old one is never used again: it is
//!   replaced, or else deleted, and noted until that is done.
//! - Before a password is deleted, the file notes the ID of its Mac, and never more than
//!   that. The password is deleted even if the file cannot be written, as the user wants it
//!   gone. The note goes once it is gone.
//! - A password whose Mac is noted is never read, even if the user wants passwords kept
//!   again. The next start deletes it, if this one could not.
//! - A new password takes the place of the old one before the note goes. The other way
//!   round, the old one could come back.
//!
//! The keeper can take long to answer, so nothing here waits for it on the thread of the
//! windows. What touches passwords takes turns (`in_turn`): the next one begins once the one
//! before it is done with the keeper and has decided what follows from its answers. So the
//! order is that in which it was asked, as if each had waited. What the user wants gone is
//! noted and written to the file at once, before its turn. Whatever a turn finds out from
//! the keeper, it asks again what is wanted before it changes anything.

use std::cell::Cell;
use std::future::Future;

use zeroize::Zeroizing;

use super::*;
use crate::vault::{Error, KEEPER_NAME, Kept};

/// The answer to something that takes its turn. Dropping it says that nobody waits for it
/// any more: what was only to be read is then not read at all.
pub type Pending<T> = async_channel::Receiver<T>;

/// A password that should be gone and is still there.
pub(super) struct NotForgotten {
    /// The ID of its Mac, which can be deleted by now.
    id: String,
    /// What to call that Mac.
    whose: String,
    why: String,
    /// Another try could help.
    can_retry: bool,
}

/// A change of a password that is not done yet. Farpane does not end without a word about
/// it (see `give_up_keeping`).
pub(super) struct Promise {
    id: String,
    risk: Risk,
}

/// Whether a password that the Mac does not take any more stays behind if this is not done.
enum Risk {
    /// A deletion is in the file already.
    None,
    /// The Mac accepted this one, and it was not read from the keeper.
    New(Mac),
    /// It differs from the one that was kept when it was sent, if that could be read.
    IfReplaces(Mac, Replaces),
}

/// Whether what was typed for a sign-in differs from the password that was kept then. It is
/// found out in its turn, so before anything that is asked for after it.
#[derive(Clone, Default)]
pub struct Replaces {
    differs: Rc<Cell<bool>>,
    /// Keeps the question from being dropped while anyone may still need the answer.
    asked: Option<Pending<()>>,
}

impl From<bool> for Replaces {
    fn from(differs: bool) -> Self {
        Self {
            differs: Rc::new(Cell::new(differs)),
            asked: None,
        }
    }
}

impl Running {
    /// What says when the keeper of a test is called.
    #[cfg(test)]
    pub fn hold_passwords(&self) -> crate::vault::Hold {
        self.vault.hold()
    }

    /// Do `what` once everything that was asked for before it is done.
    fn in_turn<T: 'static, F: Future<Output = T> + 'static>(
        &mut self,
        promise: Option<Promise>,
        cx: &mut Context<Self>,
        what: impl FnOnce(WeakEntity<Self>, AsyncApp) -> F + 'static,
    ) -> Pending<T> {
        let (answer, pending) = async_channel::bounded(1);
        let (done, next) = async_channel::bounded::<()>(1);
        let before = self.turn.replace(next);
        let number = promise.map(|promise| {
            self.promises += 1;
            self.promised.insert(self.promises, promise);
            self.promises
        });
        cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                // It closes as that turn is over.
                let _ = before.recv().await;
            }
            // A read that nobody waits for would only ask the user to unlock for nothing.
            if number.is_some() || !answer.is_closed() {
                let answered = what(this.clone(), cx.clone()).await;
                let _ = answer.try_send(answered);
            }
            drop(done);
            if let Some(number) = number {
                let _ = this.update(cx, |this, cx| this.kept(number, cx));
            }
        })
        .detach();
        pending
    }

    fn kept(&mut self, number: u64, cx: &mut Context<Self>) {
        self.promised.remove(&number);
        if self.promised.is_empty() && std::mem::take(&mut self.ends_after_keeping) {
            self.end_if_done(cx);
        }
    }

    /// Farpane ends, and the keeper has not answered. A password that the Mac does not take
    /// any more is noted, so the next start deletes it and does not send it. Deletions are
    /// noted already.
    pub(super) fn give_up_keeping(&mut self) {
        if self.promised.is_empty() {
            return;
        }
        log::warn!("Farpane ends before everything about passwords was done");
        for promise in std::mem::take(&mut self.promised).into_values() {
            let at_risk = match promise.risk {
                Risk::None => false,
                Risk::New(mac) => self.mac(&mac.id).is_some(),
                Risk::IfReplaces(mac, replaces) => {
                    replaces.differs.get() && self.wants_password(&mac)
                }
            };
            if at_risk && self.vault.may_change().is_ok() {
                self.store.note(&promise.id);
                self.changes += 1;
            }
        }
    }

    /// The saved Mac still wants a password kept, for this address and user.
    fn wants_password(&self, mac: &Mac) -> bool {
        self.mac(&mac.id)
            .is_some_and(|saved| saved.remember && vault::is_same_login(saved, mac))
    }

    /// The password for this Mac, if one is kept for its address and user.
    pub fn password(&mut self, mac: &Mac, cx: &mut Context<Self>) -> Pending<vault::Result<Kept>> {
        let mac = mac.clone();
        self.in_turn(None, cx, move |this, mut cx| async move {
            read(&this, &mac, &mut cx).await
        })
    }

    /// Find out whether `typed`, which is being sent now, differs from the password that is
    /// kept. The keeper may not be readable any more by the time the Mac answers.
    pub fn replaces(
        &mut self,
        mac: &Mac,
        typed: Zeroizing<String>,
        cx: &mut Context<Self>,
    ) -> Replaces {
        let mac = mac.clone();
        let mut replaces = Replaces::default();
        let differs = replaces.differs.clone();
        replaces.asked = Some(self.in_turn(None, cx, move |this, mut cx| async move {
            let saved = read(&this, &mac, &mut cx).await;
            differs.set(matches!(saved, Ok(Kept::Password(old)) if *old != *typed));
        }));
        replaces
    }

    /// The Mac let the user in with this password. Keep it, unless the user does not want that
    /// by now, has deleted the Mac or signs in elsewhere. Says what went wrong otherwise.
    /// Whatever that is, the one from before does not go to the Mac again. `is_new` if the
    /// password was not read from the keeper.
    pub fn keep_password(
        &mut self,
        mac: &Mac,
        password: &str,
        is_new: bool,
        cx: &mut Context<Self>,
    ) -> Pending<Result<(), String>> {
        let (mac, password) = (mac.clone(), Zeroizing::new(password.to_owned()));
        let risk = match is_new {
            true => Risk::New(mac.clone()),
            false => Risk::None,
        };
        let promise = Promise {
            id: mac.id.clone(),
            risk,
        };
        self.in_turn(Some(promise), cx, move |this, mut cx| async move {
            keep(&this, &mac, &password, &mut cx).await
        })
    }

    /// The Mac let the user in with this password, which is not to be kept. If another one is
    /// kept for this login, retire it. If the vault cannot be read, only retire a
    /// password known to differ at submission. A late answer must never
    /// delete an unreadable credential belonging to a different account. Says whether it
    /// was retired.
    pub fn drop_password(
        &mut self,
        mac: &Mac,
        accepted: &str,
        replaces: impl Into<Replaces>,
        cx: &mut Context<Self>,
    ) -> Pending<bool> {
        let (mac, accepted) = (mac.clone(), Zeroizing::new(accepted.to_owned()));
        let replaces = replaces.into();
        let promise = Promise {
            id: mac.id.clone(),
            risk: Risk::IfReplaces(mac.clone(), replaces.clone()),
        };
        self.in_turn(Some(promise), cx, move |this, mut cx| async move {
            retire(&this, &mac, &accepted, &replaces, &mut cx).await
        })
    }

    /// The user wants passwords of this Mac kept from now on, or not.
    pub fn set_remember(&mut self, id: &str, remember: bool, cx: &mut Context<Self>) {
        self.change(id, |mac| mac.remember = remember, cx);
        // One for another address or of an earlier version may still be there.
        if !remember {
            self.forget(id, cx);
        }
    }

    /// Forget this Mac and its password.
    pub fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(mac) = self.store.remove(id) {
            self.deleted.push(mac.title().to_owned());
        }
        self.forget(id, cx);
    }

    /// Delete the password of the Mac with this ID. If that fails, it is noted for later, and
    /// the start window says so.
    fn forget(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.note_to_forget(id, cx) {
            self.queue_forget(id.to_owned(), false, cx);
        }
    }

    /// Note that the password is to be deleted, and write that down now. False if it is not
    /// this Farpane's to delete.
    fn note_to_forget(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let may = self.vault.may_change();
        if may.is_ok() {
            self.store.note(id);
        }
        self.save_soon(cx);
        self.save_now();
        match may {
            Ok(()) => true,
            Err(error) => {
                self.not_forgotten(id, &error);
                false
            }
        }
    }

    /// Delete it in its turn. `quiet` where this account has no place for passwords, as the
    /// user can do nothing about that and is not told each time.
    fn queue_forget(&mut self, id: String, quiet: bool, cx: &mut Context<Self>) {
        self.to_forget.push(id.clone());
        let promise = Promise {
            id: id.clone(),
            risk: Risk::None,
        };
        self.in_turn(Some(promise), cx, move |this, mut cx| async move {
            let _ = this.update(&mut cx, |this, _| {
                if let Some(at) = this.to_forget.iter().position(|it| *it == id) {
                    this.to_forget.remove(at);
                }
            });
            forget_now(&this, &id, quiet, &mut cx).await;
        });
    }

    /// The password that is noted for this ID is not there any more. If the file is still to
    /// be written, that takes the note out as well, and does not have to be tried once more.
    /// What is told about other Macs stays.
    fn has_gone(&mut self, id: &str, cx: &mut Context<Self>) {
        self.not_forgotten.retain(|it| it.id != id);
        // It is to be deleted once more, and the note stays until then.
        if self.to_forget.iter().any(|it| it == id) {
            return;
        }
        if self.store.has_gone(id) && !self.is_unsaved() {
            self.save_soon(cx);
        }
    }

    /// Delete what an earlier start, or an earlier try, could not.
    pub fn forget_again(&mut self, cx: &mut Context<Self>) {
        if self.vault.may_change().is_err() {
            self.not_forgotten.clear();
            return;
        }
        let noted = self.store.noted().to_vec();
        self.not_forgotten.retain(|it| noted.contains(&it.id));
        for id in noted {
            self.queue_forget(id, true, cx);
        }
        cx.notify();
    }

    fn not_forgotten(&mut self, id: &str, error: &Error) {
        log::warn!("a password that should be gone could not be deleted");
        let whose = self.mac(id).map_or("a deleted Mac", Mac::title).to_owned();
        self.not_forgotten.retain(|it| it.id != id);
        self.not_forgotten.push(NotForgotten {
            id: id.to_owned(),
            whose,
            why: error.to_string(),
            can_retry: matches!(error, Error::Failed(_)),
        });
    }

    /// Why passwords that should be gone are still there, and whether another try could help.
    pub fn forget_problem(&self) -> Option<(SharedString, bool)> {
        let last = self.not_forgotten.last()?;
        let whose = match self.not_forgotten.len() {
            1 => format!("password of {}", last.whose),
            count => format!("passwords of {count} Macs"),
        };
        let why = &last.why;
        let text = format!("The {whose} could not be deleted in {KEEPER_NAME}: {why}");
        let can_retry = self.not_forgotten.iter().any(|it| it.can_retry);
        Some((text.into(), can_retry))
    }

    /// The user has read it. The next start tries again.
    pub fn close_forget_problem(&mut self) {
        self.not_forgotten.clear();
    }
}

// What follows is only called within a turn.

async fn read(this: &WeakEntity<Running>, mac: &Mac, cx: &mut AsyncApp) -> vault::Result<Kept> {
    let is_noted = |this: &Running| this.store.is_noted(&mac.id);
    let call = this.update(cx, |this, _| {
        (!is_noted(this)).then(|| this.vault.start_load(mac))
    });
    let Ok(Some(call)) = call else {
        return Ok(Kept::Nothing);
    };
    let kept = call.await;
    // It may have been noted while the keeper answered.
    match this.read_with(cx, |this, _| is_noted(this)) {
        Ok(false) => kept,
        _ => Ok(Kept::Nothing),
    }
}

async fn forget_now(this: &WeakEntity<Running>, id: &str, quiet: bool, cx: &mut AsyncApp) {
    let Ok(call) = this.update(cx, |this, _| this.vault.start_forget(id)) else {
        return;
    };
    let done = call.await;
    let _ = this.update(cx, |this, cx| {
        match done {
            Ok(()) => this.has_gone(id, cx),
            Err(Error::Unavailable) if quiet => this.not_forgotten.retain(|it| it.id != id),
            Err(error) => this.not_forgotten(id, &error),
        }
        cx.notify();
    });
}

/// What follows from what a turn has found out so far.
enum Next {
    Done(Result<(), String>),
    /// The password is not wanted any more.
    Retire,
    /// Delete what is there, and say this.
    Forget(String),
}

/// What [`keep`] does once the keeper has said what it has.
enum First {
    /// Keep the password, in place of what the keeper had before.
    Write(vault::Call<()>, vault::Result<Kept>),
    Then(Next),
}

async fn keep(
    this: &WeakEntity<Running>,
    mac: &Mac,
    password: &str,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let call = this.update(cx, |this, _| {
        (this.wants_password(mac)).then(|| this.vault.start_load(mac))
    });
    let Ok(call) = call else {
        return Ok(());
    };
    let mut next = Next::Retire;
    if let Some(call) = call {
        let before = call.await;
        let first = this
            .update(cx, |this, cx| {
                // The user may have changed their mind while the keeper answered.
                if !this.wants_password(mac) {
                    return First::Then(Next::Retire);
                }
                let is_kept = !this.store.is_noted(&mac.id)
                    && matches!(&before, Ok(Kept::Password(kept)) if **kept == *password);
                if is_kept {
                    return First::Then(Next::Done(Ok(())));
                }
                this.save_now();
                cx.notify();
                if this.is_unsaved() && !matches!(before, Ok(Kept::Password(_))) {
                    let why = "The password is not saved, as your changes could not be saved.";
                    // It could be one for this address and user all the same.
                    return First::Then(match before {
                        Err(Error::Failed(_)) => Next::Forget(why.into()),
                        _ => Next::Done(Err(why.into())),
                    });
                }
                First::Write(this.vault.start_save(mac, password), before)
            })
            .unwrap_or(First::Then(Next::Done(Ok(()))));
        next = match first {
            First::Then(next) => next,
            First::Write(call, before) => {
                let written = call.await;
                this.update(cx, |this, cx| {
                    cx.notify();
                    let Err(error) = written else {
                        this.has_gone(&mac.id, cx);
                        return Next::Done(Ok(()));
                    };
                    let why = format!("The password could not be saved in {KEEPER_NAME}: {error}");
                    match (&error, before) {
                        (_, Ok(Kept::Nothing)) | (Error::Unavailable, _) => {}
                        // It is not this Farpane's to delete, nor is the file that would get the
                        // note. So the note only counts until Farpane ends.
                        (Error::LeftAlone(_), _) => this.store.note(&mac.id),
                        (Error::Failed(_), _) => return Next::Forget(why),
                    }
                    Next::Done(Err(why))
                })
                .unwrap_or(Next::Done(Ok(())))
            }
        };
    }
    match next {
        Next::Done(done) => done,
        Next::Retire => {
            retire(this, mac, password, &false.into(), cx).await;
            Ok(())
        }
        Next::Forget(why) => {
            let may = this.update(cx, |this, cx| this.note_to_forget(&mac.id, cx));
            if may.unwrap_or(false) {
                forget_now(this, &mac.id, false, cx).await;
            }
            Err(why)
        }
    }
}

async fn retire(
    this: &WeakEntity<Running>,
    mac: &Mac,
    accepted: &str,
    replaces: &Replaces,
    cx: &mut AsyncApp,
) -> bool {
    let saved = read(this, mac, cx).await;
    let delete = this.update(cx, |this, cx| {
        let retire = match saved {
            Ok(Kept::Password(kept)) => *kept != accepted,
            Err(Error::Failed(_)) if replaces.differs.get() => this.wants_password(mac),
            _ => false,
        };
        let may = this.vault.may_change().is_ok();
        if retire && may {
            return (true, this.note_to_forget(&mac.id, cx));
        }
        if retire {
            // A protected store can only suppress the password for this run.
            this.store.note(&mac.id);
        }
        (retire, false)
    });
    let Ok((retired, delete)) = delete else {
        return false;
    };
    if delete {
        forget_now(this, &mac.id, false, cx).await;
    }
    retired
}
