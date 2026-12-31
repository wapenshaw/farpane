//! The Secret Service of the desktop, such as GNOME Keyring or KWallet. It keeps what is in
//! it encrypted for this account.
//!
//! What each password is listed with is a contract, as with the names that Windows gets.
//! **It must never change after a release**, or every saved password would be asked for
//! again and the old items would stay behind:
//!
//! | Attribute | Value |
//! | --- | --- |
//! | `application` | `farpane` |
//! | `namespace` | [`Entry::app`] as it is: `Farpane` for the usual folder, `Farpane portable` for the portable one, `Farpane in <folder>` for another one |
//! | `mac` | [`Entry::id`] |
//!
//! All three are on every item and every search asks for all three. So one folder never
//! finds what belongs to another. The address and the user that a password is for are with
//! the secret, as on Windows, and not in an attribute, as attributes are not encrypted.
//!
//! Only the service is used. `oo7` also has a keyring in a file, which would be a file of
//! Farpane's own, and nothing here leads to it.
//!
//! [`Keeper`] is synchronous and is used on one thread of its own, where the next call waits
//! for this one, so every wait has an end. Farpane asks for nothing more after it. What the
//! service already got it can still do, and its window for unlocking can stay on the screen.
//!
//! Where there is no service or no keyring, this says [`Error::Unavailable`]. Where there is
//! one that is locked or says no, it says [`Error::Failed`]: a password may well be in it,
//! so the one that it stands for has to be noted and not used again.

use std::cell::Cell;
use std::collections::HashMap;
use std::future::Future;
use std::time::{Duration, Instant};

use oo7::Secret;
use oo7::dbus::{Collection, Item, Service};
use zeroize::Zeroizing;

use super::{Entry, Error, Keeper, Result};
// The connection to the bus is read by threads of its own.
use crate::block_on::within;

/// For the service to do what needs nothing from the user.
const ANSWER: Duration = Duration::from_secs(5);
/// For the user to unlock the keyring, in the window that the system shows for it.
const UNLOCK: Duration = Duration::from_secs(30);
/// For this long after the service did not answer, it is not waited for again. One thing
/// that the user does can take several calls.
const NOT_AGAIN: Duration = Duration::from_secs(3);
/// For this long after the user did not unlock the keyring, they are not asked again.
/// Farpane reads a password when a Mac is shown or a menu opens, and each time would be a
/// window to close. A keyring that was unlocked by then is used all the same.
const NOT_ASKED: Duration = Duration::from_secs(120);

const LOCKED: &str = "it is locked, and was not unlocked.";
const SILENT: &str = "it did not answer in time.";
const REFUSED: &str = "it did not do what Farpane asked.";

pub struct SecretService;

/// What it is called, for the user.
pub const NAME: &str = "the system's password service";
/// What is said where the user chooses to have a password kept.
pub const KEEPS: &str = "The system's password service keeps it";

/// What an item is found by. See the table above.
fn attributes(entry: &Entry) -> HashMap<&'static str, &str> {
    HashMap::from([
        ("application", "farpane"),
        ("namespace", entry.app.as_str()),
        ("mac", entry.id.as_str()),
    ])
}

/// What a password manager lists it as. It can change, as nothing is found by it.
fn label(entry: &Entry) -> String {
    format!("Farpane password for a saved Mac ({})", entry.id)
}

thread_local! {
    /// When the service last did not answer.
    static SILENT_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    /// When the user last did not unlock the keyring.
    static REFUSED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn is_within(at: Option<Instant>, time: Duration) -> bool {
    at.is_some_and(|at| at.elapsed() < time)
}

/// What the service did with something that it was asked for. What it says can name
/// objects and more, so it is not passed on.
fn done<T>(what: impl Future<Output = std::result::Result<T, oo7::dbus::Error>>) -> Result<T> {
    match within(ANSWER, what) {
        Some(Ok(done)) => Ok(done),
        Some(Err(_)) => Err(Error::Failed(REFUSED.into())),
        None => {
            SILENT_AT.set(Some(Instant::now()));
            Err(Error::Failed(SILENT.into()))
        }
    }
}

/// A connection, and the keyring that passwords go to. None is made if there is none.
fn open() -> Result<(Service, Collection)> {
    if is_within(SILENT_AT.get(), NOT_AGAIN) {
        return Err(Error::Unavailable);
    }
    let open = async {
        let service = Service::encrypted().await?;
        let usual = service.with_alias(Service::DEFAULT_COLLECTION).await?;
        Ok::<_, oo7::dbus::Error>(usual.map(|usual| (service, usual)))
    };
    match within(ANSWER, open) {
        Some(Ok(Some(open))) => Ok(open),
        Some(_) => Err(Error::Unavailable),
        None => {
            SILENT_AT.set(Some(Instant::now()));
            Err(Error::Unavailable)
        }
    }
}

/// A locked keyring can look empty, so nothing is read or deleted in one.
fn unlock(keyring: &Collection) -> Result<()> {
    if !done(keyring.is_locked())? {
        REFUSED_AT.set(None);
        return Ok(());
    }
    let locked = Error::Failed(LOCKED.into());
    if is_within(REFUSED_AT.get(), NOT_ASKED) {
        return Err(locked);
    }
    // The user may dismiss it, or leave it there.
    let asked = within(UNLOCK, keyring.unlock(None));
    if matches!(asked, Some(Ok(()))) && !done(keyring.is_locked())? {
        return Ok(());
    }
    REFUSED_AT.set(Some(Instant::now()));
    Err(locked)
}

/// The items of this entry, those in the keyring for new ones first. Another keyring may
/// have been that one when the password was saved.
fn find(entry: &Entry) -> Result<Vec<Item>> {
    let (service, usual) = open()?;
    unlock(&usual)?;
    let wanted = attributes(entry);
    let mut found = done(usual.search_items(&wanted))?;
    for keyring in done(service.collections())? {
        if keyring.path() == usual.path() {
            continue;
        }
        let there = done(keyring.search_items(&wanted))?;
        if !there.is_empty() {
            unlock(&keyring)?;
            found.extend(there);
        }
    }
    Ok(found)
}

impl Keeper for SecretService {
    /// The user's name is not kept apart from the secret, which has it already.
    fn write(&self, entry: &Entry, _: &str, secret: &[u8]) -> Result<()> {
        let (_service, usual) = open()?;
        unlock(&usual)?;
        let (label, attributes) = (label(entry), attributes(entry));
        let secret = Secret::blob(secret);
        done(usual.create_item(&label, &attributes, secret, true, None))?;
        Ok(())
    }

    fn read(&self, entry: &Entry) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let Some(item) = find(entry)?.into_iter().next() else {
            return Ok(None);
        };
        // It clears its own copy when it is dropped.
        let secret = done(item.secret())?;
        let bytes = secret.as_bytes();
        Ok((!bytes.is_empty()).then(|| Zeroizing::new(bytes.to_vec())))
    }

    fn delete(&self, entry: &Entry) -> Result<()> {
        for item in find(entry)? {
            done(item.delete(None))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::future;
    use std::thread;

    use super::*;
    use crate::folders::Trial;
    use crate::macs::Mac;
    use crate::vault::{Kept, Vault};

    fn entry(app: &str, id: &str) -> Entry {
        Entry {
            app: app.into(),
            id: id.into(),
        }
    }

    #[test]
    fn what_a_password_is_found_by_stays_as_it_is() {
        for app in ["Farpane", "Farpane in /tmp/try"] {
            let entry = entry(app, "try-00ff");
            let expected = [("application", "farpane"), ("mac", "try-00ff")];
            let mut expected = HashMap::from(expected);
            expected.insert("namespace", app);
            assert_eq!(attributes(&entry), expected);
            assert_eq!(label(&entry), "Farpane password for a saved Mac (try-00ff)");
        }
    }

    /// Makes no call to a service.
    #[test]
    fn every_folder_and_every_mac_has_items_of_its_own() {
        let trial = Trial::new();
        let (one, two) = (trial.0.join("one"), trial.0.join("two"));
        let vaults = [Vault::usual(), Vault::apart(&one), Vault::apart(&two)];
        let mut seen = Vec::new();
        for vault in &vaults {
            for id in ["try-a", "try-b"] {
                let entry = vault.entry(id);
                let found_by = (entry.app.clone(), entry.id.clone());
                assert_eq!(attributes(&entry)["namespace"], found_by.0);
                assert_eq!(attributes(&entry)["mac"], found_by.1);
                assert!(!seen.contains(&found_by));
                seen.push(found_by);
            }
        }
        let again = two.join("..").join("one");
        assert_eq!(Vault::apart(&again).app, vaults[1].app);
    }

    struct Dropped<'a>(&'a Cell<bool>);

    impl Drop for Dropped<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[test]
    fn a_wait_ends_and_what_was_waited_for_is_dropped() {
        assert_eq!(within(ANSWER, future::ready(7)), Some(7));
        let dropped = Cell::new(false);
        let guard = Dropped(&dropped);
        let started = Instant::now();
        let never = within(Duration::from_millis(100), async move {
            let _guard = guard;
            future::pending::<()>().await;
        });
        assert!(never.is_none() && dropped.get());
        let took = started.elapsed();
        assert!((Duration::from_millis(100)..ANSWER).contains(&took));
    }

    // The rest talk to a real service. To keep them away from anyone's own keyring, they
    // run only where FARPANE_PRIVATE_KEYRING repeats the address of the session bus, which
    // is meant for one that `dbus-run-session` made with a home of its own.

    fn only_on_a_private_bus() {
        let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
        let private = std::env::var("FARPANE_PRIVATE_KEYRING").ok();
        assert!(
            bus.is_some() && bus == private,
            "set FARPANE_PRIVATE_KEYRING to DBUS_SESSION_BUS_ADDRESS, on a private bus only"
        );
    }

    /// A folder of its own, whose passwords are deleted however the test ends.
    struct Disposable {
        folder: Trial,
        macs: [Mac; 2],
    }

    impl Disposable {
        fn new() -> Self {
            only_on_a_private_bus();
            let mac = || Mac {
                id: format!("try-{:016x}", rand::random::<u64>()),
                address: "127.0.0.1:1".into(),
                user: "alex".into(),
                remember: true,
                ..Mac::default()
            };
            Self {
                folder: Trial::new(),
                macs: [mac(), mac()],
            }
        }

        fn vault(&self, name: &str) -> Vault {
            Vault::apart(&self.folder.0.join(name))
        }
    }

    impl Drop for Disposable {
        fn drop(&mut self) {
            for name in ["one", "two"] {
                for mac in &self.macs {
                    let _ = self.vault(name).forget(&mac.id);
                }
            }
        }
    }

    fn holds(vault: &Vault, mac: &Mac, password: &str) -> bool {
        matches!(vault.load(mac), Ok(Kept::Password(kept)) if *kept == password)
    }

    fn is_empty(vault: &Vault, mac: &Mac) -> bool {
        matches!(vault.load(mac), Ok(Kept::Nothing))
    }

    /// How many items are listed with all of these, in every keyring.
    fn count(wanted: &HashMap<&str, &str>) -> usize {
        let count = async {
            let service = Service::encrypted().await?;
            let mut count = 0;
            for keyring in service.collections().await? {
                count += keyring.search_items(wanted).await?.len();
            }
            Ok::<_, oo7::dbus::Error>(count)
        };
        within(ANSWER, count).unwrap().unwrap()
    }

    fn usual_count() -> usize {
        count(&HashMap::from([
            ("application", "farpane"),
            ("namespace", "Farpane"),
        ]))
    }

    #[test]
    #[ignore = "needs a Secret Service"]
    fn a_password_is_kept_replaced_and_forgotten_in_the_secret_service() {
        let ours = Disposable::new();
        let (vault, mac) = (ours.vault("one"), &ours.macs[0]);
        let before = usual_count();
        let entry = vault.entry(&mac.id);
        assert!(is_empty(&vault, mac));
        for password in ["made-up old", "made-up pässwörd 🐎"] {
            vault.save(mac, password).unwrap();
            assert!(holds(&vault, mac, password));
            assert_eq!(count(&attributes(&entry)), 1);
            let mut other = mac.clone();
            other.user = "sam".into();
            assert!(matches!(vault.load(&other), Ok(Kept::Unbound)));
        }
        // What a fresh start reads, and exactly the bytes that were written.
        assert!(holds(&ours.vault("one"), mac, "made-up pässwörd 🐎"));
        SecretService
            .write(&entry, "alex", b"\xff\x00made-up")
            .unwrap();
        let kept = SecretService.read(&entry).unwrap().unwrap();
        assert!(*kept == b"\xff\x00made-up");
        vault.forget(&mac.id).unwrap();
        assert!(is_empty(&vault, mac));
        assert_eq!(count(&attributes(&entry)), 0);
        assert_eq!(usual_count(), before);
    }

    #[test]
    #[ignore = "needs a Secret Service"]
    fn deleting_a_password_that_is_not_there_is_fine() {
        let ours = Disposable::new();
        let vault = ours.vault("one");
        for _ in 0..2 {
            assert_eq!(vault.forget(&ours.macs[0].id), Ok(()));
        }
    }

    #[test]
    #[ignore = "needs a Secret Service"]
    fn two_folders_do_not_see_each_others_passwords_in_the_secret_service() {
        let ours = Disposable::new();
        let (one, two, mac) = (ours.vault("one"), ours.vault("two"), &ours.macs[0]);
        let before = usual_count();
        one.save(mac, "made-up one").unwrap();
        assert!(is_empty(&two, mac));
        assert_eq!(two.forget(&mac.id), Ok(()));
        assert!(holds(&one, mac, "made-up one"));
        two.save(mac, "made-up two").unwrap();
        assert!(holds(&one, mac, "made-up one") && holds(&two, mac, "made-up two"));
        one.forget(&mac.id).unwrap();
        assert!(is_empty(&one, mac) && holds(&two, mac, "made-up two"));
        assert_eq!(usual_count(), before);
    }

    #[test]
    #[ignore = "needs a session bus without a Secret Service"]
    fn without_a_secret_service_nothing_is_kept_and_nothing_waits() {
        let ours = Disposable::new();
        let (vault, mac) = (ours.vault("one"), &ours.macs[0]);
        let started = Instant::now();
        assert_eq!(vault.save(mac, "made-up"), Err(Error::Unavailable));
        assert!(matches!(vault.load(mac), Err(Error::Unavailable)));
        assert_eq!(vault.forget(&mac.id), Err(Error::Unavailable));
        assert!(started.elapsed() < ANSWER);
        assert!(Trial::names(&ours.folder.0.join("one")).is_empty());
    }

    /// It leaves the keyring locked, so it runs alone.
    #[test]
    #[ignore = "needs a Secret Service whose keyring it may lock; run it alone"]
    fn a_locked_keyring_is_neither_empty_nor_waited_for_without_end() {
        let ours = Disposable::new();
        let (vault, mac) = (ours.vault("one"), ours.macs[0].clone());
        vault.save(&mac, "made-up").unwrap();
        let lock = async {
            let service = Service::encrypted().await?;
            let usual = service.with_alias(Service::DEFAULT_COLLECTION).await?;
            usual.unwrap().lock(None).await
        };
        within(ANSWER, lock).unwrap().unwrap();

        let locked = Error::Failed(LOCKED.into());
        let started = Instant::now();
        assert_eq!(vault.load(&mac).err(), Some(locked.clone()));
        let first = started.elapsed();
        assert!(first < UNLOCK + ANSWER, "{first:?}");
        // After it, nothing asks or waits again, and a password that is there is not
        // reported as gone.
        thread::sleep(NOT_AGAIN);
        let started = Instant::now();
        assert_eq!(vault.save(&mac, "made-up new"), Err(locked.clone()));
        assert_eq!(vault.forget(&mac.id), Err(locked.clone()));
        assert!(started.elapsed() < Duration::from_secs(1));
        // It stays in the locked keyring, which is private and goes with its home.
    }
}
