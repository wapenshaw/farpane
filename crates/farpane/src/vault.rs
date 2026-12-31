//! Passwords, in what the system has for them, and never in a file of Farpane's.
//!
//! What belongs to which Mac is decided here, the same for every system. A [`Keeper`] only
//! keeps bytes under a name. Windows has Credential Manager, and Linux the Secret Service,
//! with the two parts of [`Entry`] as attributes (`vault/secret_service.rs`). Where there
//! is none, such as on a Linux without that service, it says [`Error::Unavailable`]. The
//! user then types the password each time.
//!
//! A keeper can take long to answer, so it is called on a thread of its own (`worker.rs`),
//! and the [`Vault`] hands out answers to be awaited.

use std::fmt;
use std::future;
use std::path::Path;
#[cfg(test)]
use std::rc::Rc;

use zeroize::Zeroizing;

use crate::folders;
use crate::macs::Mac;

mod worker;
pub use worker::Call;
use worker::Worker;
#[cfg(test)]
pub use worker::held::Hold;

#[cfg(windows)]
#[allow(unsafe_code)]
mod credential_manager;
#[cfg(windows)]
use credential_manager::CredentialManager as Usual;
#[cfg(windows)]
pub use credential_manager::{KEEPS as KEEPER_KEEPS, NAME as KEEPER_NAME};

#[cfg(target_os = "linux")]
mod secret_service;
#[cfg(target_os = "linux")]
use secret_service::SecretService as Usual;
#[cfg(target_os = "linux")]
pub use secret_service::{KEEPS as KEEPER_KEEPS, NAME as KEEPER_NAME};

/// Under what a password is kept.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    /// Farpane, or Farpane in one folder.
    pub app: String,
    /// The ID of the saved Mac.
    pub id: String,
}

/// Why a password could not be read, kept or deleted. It never holds one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Nothing here keeps passwords safely. Farpane never keeps one in another way.
    Unavailable,
    /// The passwords are not this Farpane's to change, for this reason.
    LeftAlone(&'static str),
    /// What the system said.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => {
                "it is not available for this account. You can still connect by typing the \
                 password each time."
            }
            Self::LeftAlone(why) => why,
            Self::Failed(why) => why,
        })
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// What the system has to keep secrets for this account. It has to encrypt them, or say
/// that it is not there.
pub trait Keeper {
    /// Replaces what is there.
    fn write(&self, entry: &Entry, user: &str, secret: &[u8]) -> Result<()>;
    /// None if there is nothing.
    fn read(&self, entry: &Entry) -> Result<Option<Zeroizing<Vec<u8>>>>;
    /// It is fine if there is nothing.
    fn delete(&self, entry: &Entry) -> Result<()>;
}

/// The passwords of one folder.
pub struct Vault {
    keeper: Worker,
    /// The first part of the names.
    app: String,
    /// Set if the settings are not this Farpane's to change. The passwords belong to them.
    left_alone: Option<&'static str>,
}

impl Vault {
    /// Those of the usual folder. They are found wherever that folder is.
    pub fn usual() -> Self {
        Self::of("Farpane".into())
    }

    /// Those of the portable zip. They are found wherever its folder is, as a memory stick
    /// can get another letter each time. Two such folders have Macs with other IDs, unless
    /// one is a copy of the other.
    pub fn portable() -> Self {
        Self::of("Farpane portable".into())
    }

    /// Those of the copy from the Microsoft Store. Its folder has the name of the package in
    /// it, which is Partner Center's to give, so the folder is not in these names.
    pub fn store() -> Self {
        Self::of("Farpane from the Store".into())
    }

    /// Those of any other folder, such as for a test. A saved Mac that was copied there has
    /// the same ID, and must not change the password of the real one.
    pub fn apart(folder: &Path) -> Self {
        Self::of(format!("Farpane in {}", folders::full_name(folder)))
    }

    fn of(app: String) -> Self {
        Self::on(Worker::thread(|| Box::new(Usual)), app)
    }

    /// With the keeper of a test, on the thread of the test.
    #[cfg(test)]
    pub fn with(keeper: Rc<dyn Keeper>, app: String) -> Self {
        Self::on(Worker::Here(keeper, Default::default()), app)
    }

    #[cfg(test)]
    pub fn app(&self) -> &str {
        &self.app
    }

    /// What says when the keeper of a test is called.
    #[cfg(test)]
    pub fn hold(&self) -> Hold {
        match &self.keeper {
            Worker::Here(_, hold) => hold.clone(),
            Worker::Thread(_) => panic!("only the keeper of a test can be held"),
        }
    }

    fn on(keeper: Worker, app: String) -> Self {
        Self {
            keeper,
            app,
            left_alone: None,
        }
    }

    /// From now on, passwords are read and never changed, and this is why.
    pub fn leave_alone(&mut self, why: &'static str) {
        self.left_alone = Some(why);
    }

    pub fn may_change(&self) -> Result<()> {
        self.left_alone
            .map_or(Ok(()), |why| Err(Error::LeftAlone(why)))
    }

    fn entry(&self, id: &str) -> Entry {
        Entry {
            app: self.app.clone(),
            id: id.to_owned(),
        }
    }

    pub fn start_save(&self, mac: &Mac, password: &str) -> Call<()> {
        if let Err(error) = self.may_change() {
            return Box::pin(future::ready(Err(error)));
        }
        // With room for all of it, so that no part is left behind where it grew.
        let binding = binding(mac);
        let mut secret = Zeroizing::new(Vec::with_capacity(binding.len() + password.len()));
        secret.extend_from_slice(&binding);
        secret.extend_from_slice(password.as_bytes());
        let (entry, user) = (self.entry(&mac.id), mac.user.trim().to_owned());
        self.keeper
            .call(move |keeper| keeper.write(&entry, &user, &secret))
    }

    /// A legacy or mismatched credential needs fresh sign-in. Leave it intact
    /// until the user forgets it or the Mac accepts a replacement.
    pub fn start_load(&self, mac: &Mac) -> Call<Kept> {
        if !mac.remember {
            return Box::pin(future::ready(Ok(Kept::Nothing)));
        }
        let entry = self.entry(&mac.id);
        let kept = self.keeper.call(move |keeper| keeper.read(&entry));
        let mac = mac.clone();
        Box::pin(async move {
            Ok(kept.await?.map_or(Kept::Nothing, |secret| {
                password_for(&mac, &secret).map_or(Kept::Unbound, Kept::Password)
            }))
        })
    }

    /// It is fine if there is none.
    pub fn start_forget(&self, id: &str) -> Call<()> {
        if let Err(error) = self.may_change() {
            return Box::pin(future::ready(Err(error)));
        }
        let entry = self.entry(id);
        self.keeper.call(move |keeper| keeper.delete(&entry))
    }

    /// The same, waited for. Only for tests, as Farpane never waits for the keeper.
    #[cfg(test)]
    pub fn save(&self, mac: &Mac, password: &str) -> Result<()> {
        gpui::block_on(self.start_save(mac, password))
    }

    #[cfg(test)]
    pub fn load(&self, mac: &Mac) -> Result<Kept> {
        gpui::block_on(self.start_load(mac))
    }

    #[cfg(test)]
    pub fn forget(&self, id: &str) -> Result<()> {
        gpui::block_on(self.start_forget(id))
    }
}

/// A profile can change address or account without changing ID. Keep the
/// binding with the password, so even an interrupted profile save is safe.
/// The first byte cannot occur in the old, unbound UTF-8 password format.
fn binding(mac: &Mac) -> Vec<u8> {
    let mut bytes = vec![0xff, 1];
    for field in [mac.address.trim(), mac.user.trim()] {
        bytes.extend_from_slice(&(field.len() as u64).to_le_bytes());
        bytes.extend_from_slice(field.as_bytes());
    }
    bytes
}

/// Whether a password that is kept for one of them counts for the other, if both are the
/// same saved Mac.
pub fn is_same_login(one: &Mac, other: &Mac) -> bool {
    binding(one) == binding(other)
}

/// What is kept under a Mac's ID. Without `Debug`, so that no log gets it.
#[derive(PartialEq)]
pub enum Kept {
    Nothing,
    /// For another address or user, or by a version that did not note them.
    Unbound,
    Password(Zeroizing<String>),
}

fn password_for(mac: &Mac, blob: &[u8]) -> Option<Zeroizing<String>> {
    let password = blob.strip_prefix(binding(mac).as_slice())?;
    let password = str::from_utf8(password).ok()?;
    (!password.is_empty()).then(|| Zeroizing::new(password.to_owned()))
}

/// Keepers for the tests, here and of what uses passwords.
#[cfg(test)]
pub mod fake {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    use super::*;

    pub type May = Box<dyn Fn(&'static str) -> bool>;

    /// Keeps them for as long as the test runs, and fails when the test wants it to.
    #[derive(Default)]
    pub struct Memory {
        pub all: RefCell<HashMap<Entry, (String, Vec<u8>)>>,
        pub cannot_write: Cell<bool>,
        pub cannot_read: Cell<bool>,
        pub cannot_delete: Cell<bool>,
        /// Only those of these Macs cannot be deleted, by their IDs.
        pub stuck: RefCell<Vec<&'static str>>,
        /// Told of each change before it is made, with what it is and never with a secret.
        /// It is not made if this says no.
        pub may: RefCell<Option<May>>,
    }

    impl Memory {
        fn may(&self, what: &'static str, cannot: &Cell<bool>) -> Result<()> {
            let may = || self.may.borrow().as_ref().is_none_or(|may| may(what));
            match !cannot.get() && may() {
                true => Ok(()),
                false => Err(Error::Failed("made up".into())),
            }
        }
    }

    impl Keeper for Memory {
        fn write(&self, entry: &Entry, user: &str, secret: &[u8]) -> Result<()> {
            self.may("keep", &self.cannot_write)?;
            let kept = (user.to_owned(), secret.to_vec());
            self.all.borrow_mut().insert(entry.clone(), kept);
            Ok(())
        }

        fn read(&self, entry: &Entry) -> Result<Option<Zeroizing<Vec<u8>>>> {
            if self.cannot_read.get() {
                return Err(Error::Failed("made up".into()));
            }
            let all = self.all.borrow();
            let secret = all.get(entry).map(|(_, secret)| secret.clone());
            Ok(secret.map(Zeroizing::new))
        }

        fn delete(&self, entry: &Entry) -> Result<()> {
            if self.stuck.borrow().contains(&entry.id.as_str()) {
                return Err(Error::Failed("made up".into()));
            }
            self.may("forget", &self.cannot_delete)?;
            self.all.borrow_mut().remove(entry);
            Ok(())
        }
    }

    /// A system without anything to keep passwords in.
    pub struct Missing;

    impl Keeper for Missing {
        fn write(&self, _: &Entry, _: &str, _: &[u8]) -> Result<()> {
            Err(Error::Unavailable)
        }

        fn read(&self, _: &Entry) -> Result<Option<Zeroizing<Vec<u8>>>> {
            Err(Error::Unavailable)
        }

        fn delete(&self, _: &Entry) -> Result<()> {
            Err(Error::Unavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Memory, Missing};
    use super::*;
    #[cfg(windows)]
    use crate::folders::Trial;

    fn mac(address: &str, user: &str) -> Mac {
        Mac {
            id: format!("test-{:016x}", rand::random::<u64>()),
            address: address.into(),
            user: user.into(),
            remember: true,
            ..Mac::default()
        }
    }

    fn holds(vault: &Vault, mac: &Mac, password: &str) -> bool {
        vault.load(mac).unwrap() == Kept::Password(password.to_owned().into())
    }

    /// The same saved Mac in the usual folder and in two copies of it, in what this
    /// system really has. Windows only, as it writes to the usual folder's passwords. The
    /// tests in `secret_service.rs` never do.
    #[cfg(windows)]
    #[test]
    fn each_folder_has_passwords_of_its_own() {
        let mac = mac("studio.local", "");
        let trial = Trial::new();
        let (one, two) = (trial.0.join("one"), trial.0.join("two"));
        let again = trial.0.join("two").join("..").join("ONE");
        let vaults = [Vault::usual(), Vault::apart(&one), Vault::apart(&two)];
        assert_eq!(
            vaults[1].app,
            Vault::apart(&again).app,
            "written differently"
        );
        for (vault, password) in vaults.iter().zip(["a", "b", "c"]) {
            vault.save(&mac, password).unwrap();
        }
        let [usual, one, two] = &vaults;
        let apart = holds(usual, &mac, "a") && holds(one, &mac, "b") && holds(two, &mac, "c");
        one.forget(&mac.id).unwrap();
        let gone = one.load(&mac).unwrap() == Kept::Nothing;
        let others = holds(usual, &mac, "a") && holds(two, &mac, "c");
        for vault in &vaults {
            vault.forget(&mac.id).unwrap();
        }
        assert!(apart && gone && others);
    }

    #[test]
    fn two_macs_at_one_address_have_passwords_of_their_own() {
        let keeper = Rc::new(Memory::default());
        let vault = Vault::with(keeper.clone(), "Farpane".into());
        let (one, two) = (mac("studio.local", "al"), mac("studio.local", "al"));
        vault.save(&one, "a").unwrap();
        assert!(vault.load(&two).unwrap() == Kept::Nothing);
        vault.save(&two, "b").unwrap();
        vault.forget(&two.id).unwrap();
        assert!(holds(&vault, &one, "a"));
        let kept = keeper.all.borrow();
        let entry = Entry {
            app: "Farpane".into(),
            id: one.id,
        };
        assert_eq!(kept.keys().collect::<Vec<_>>(), [&entry]);
        assert_eq!(kept[&entry].0, "al");
    }

    /// Nothing takes its place, and the user reads what to do.
    #[test]
    fn without_a_keeper_no_password_is_kept_anywhere() {
        let vault = Vault::with(Rc::new(Missing), "Farpane".into());
        let mac = mac("studio.local", "al");
        assert_eq!(vault.save(&mac, "secret"), Err(Error::Unavailable));
        assert!(matches!(vault.load(&mac), Err(Error::Unavailable)));
        assert_eq!(vault.forget(&mac.id), Err(Error::Unavailable));
        assert!(Error::Unavailable.to_string().contains("by typing"));
    }

    /// Passwords that were kept before addresses were compared by what they mean. This
    /// must never change, or every saved password would be asked for again.
    #[test]
    fn a_password_belongs_to_the_address_as_it_was_typed() {
        let mac = |address: &str| mac(address, "alex");
        let kept = b"\xff\x01\x0c\0\0\0\0\0\0\0Studio.local\x04\0\0\0\0\0\0\0alexsecret";
        for address in ["Studio.local", " Studio.local "] {
            let password = password_for(&mac(address), kept);
            assert!(password.is_some_and(|password| *password == "secret"));
        }
        // The same place, but the user has to sign in there once more.
        for address in ["studio.local", "Studio.local:5900", "Studio.local."] {
            assert!(password_for(&mac(address), kept).is_none(), "{address}");
        }
    }

    /// Windows only: it keeps them in what the system really has, with those of the usual
    /// folder.
    #[cfg(windows)]
    #[test]
    fn a_password_is_kept_replaced_and_forgotten() {
        let vault = Vault::usual();
        let mac = mac("studio.local:5901", "alex");
        assert!(vault.load(&mac).unwrap() == Kept::Nothing);
        assert!(password_for(&mac, b"unbound legacy password").is_none());
        for password in ["correct horse", "pässwörd 🐎"] {
            vault.save(&mac, password).unwrap();
            let mut edited = mac.clone();
            edited.user = "sam".into();
            assert!(vault.load(&edited).unwrap() == Kept::Unbound);
            edited.user.clone_from(&mac.user);
            for address in ["other.local:5901", "studio.local:5900"] {
                edited.address = address.into();
                assert!(vault.load(&edited).unwrap() == Kept::Unbound);
            }
            let kept = Kept::Password(password.to_owned().into());
            assert!(vault.load(&mac).unwrap() == kept);
            let unwanted = Mac {
                remember: false,
                ..mac.clone()
            };
            assert!(vault.load(&unwanted).unwrap() == Kept::Nothing);
        }
        vault.forget(&mac.id).unwrap();
        assert!(vault.load(&mac).unwrap() == Kept::Nothing);
        vault.forget(&mac.id).unwrap();
    }
}
