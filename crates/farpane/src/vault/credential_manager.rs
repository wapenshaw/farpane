//! Windows Credential Manager. Windows encrypts what is in it for this account on this PC.

use std::ptr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND};
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{HSTRING, PWSTR};
use zeroize::{Zeroize as _, Zeroizing};

use super::{Entry, Error, Keeper, Result};

pub struct CredentialManager;

/// What it is called, for the user.
pub const NAME: &str = "Windows Credential Manager";
/// What is said where the user chooses to have a password kept.
pub const KEEPS: &str = "Windows Credential Manager keeps it";

/// One change at a time. Of two at once, Windows can lose one, so that a password that
/// was forgotten is there again.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What Credential Manager lists it as. This must never change, or every saved password
/// would be asked for again.
fn name(entry: &Entry) -> HSTRING {
    format!("{}/{}", entry.app, entry.id).into()
}

fn is(error: &windows::core::Error, code: windows::Win32::Foundation::WIN32_ERROR) -> bool {
    error.code() == code.to_hresult()
}

fn failed(error: windows::core::Error) -> Error {
    // Such as where a policy forbids it, or for an account without a profile.
    if is(&error, ERROR_NO_SUCH_LOGON_SESSION) {
        return Error::Unavailable;
    }
    Error::Failed(error.message())
}

impl Keeper for CredentialManager {
    fn write(&self, entry: &Entry, user: &str, secret: &[u8]) -> Result<()> {
        let (name, user) = (name(entry), HSTRING::from(user));
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_ptr().cast_mut()),
            UserName: PWSTR(user.as_ptr().cast_mut()),
            CredentialBlobSize: secret.len() as u32,
            CredentialBlob: secret.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        let _alone = alone();
        // SAFETY: Everything it points to outlives the call, which only reads it.
        unsafe { CredWriteW(&credential, 0) }.map_err(failed)
    }

    fn read(&self, entry: &Entry) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let name = name(entry);
        let mut found = ptr::null_mut();
        let _alone = alone();
        // SAFETY: On success `found` is a credential that is ours to free, with a
        // blob of the size it gives.
        unsafe {
            match CredReadW(&name, CRED_TYPE_GENERIC, None, &mut found) {
                Err(error) if is(&error, ERROR_NOT_FOUND) => return Ok(None),
                read => read.map_err(failed)?,
            }
            let credential = &*found;
            let size = credential.CredentialBlobSize as usize;
            let secret = (size > 0).then(|| {
                let secret = std::slice::from_raw_parts_mut(credential.CredentialBlob, size);
                let copied = Zeroizing::new(secret.to_vec());
                secret.zeroize();
                copied
            });
            CredFree(found.cast());
            Ok(secret)
        }
    }

    fn delete(&self, entry: &Entry) -> Result<()> {
        let name = name(entry);
        let _alone = alone();
        // SAFETY: The name outlives the call.
        match unsafe { CredDeleteW(&name, CRED_TYPE_GENERIC, None) } {
            Err(error) if is(&error, ERROR_NOT_FOUND) => Ok(()),
            result => result.map_err(failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_stay_as_they_have_always_been() {
        for (app, shown) in [
            ("Farpane", "Farpane/00ff"),
            (r"Farpane in C:\try", r"Farpane in C:\try/00ff"),
        ] {
            let entry = Entry {
                app: app.into(),
                id: "00ff".into(),
            };
            assert_eq!(name(&entry), shown);
        }
    }

    #[test]
    fn a_pc_without_a_place_for_passwords_is_told_apart() {
        let error = |code: windows::Win32::Foundation::WIN32_ERROR| {
            failed(windows::core::Error::from_hresult(code.to_hresult()))
        };
        assert!(matches!(
            error(ERROR_NO_SUCH_LOGON_SESSION),
            Error::Unavailable
        ));
        assert!(matches!(error(ERROR_NOT_FOUND), Error::Failed(_)));
    }
}
