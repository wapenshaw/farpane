//! Where Windows keeps the user's files, which can be moved, for example to OneDrive.

use std::path::{Path, PathBuf};
use std::ptr;

use anyhow::Context as _;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::Packaging::Appx::{
    GetCurrentPackageFamilyName, PACKAGE_FAMILY_NAME_MAX_LENGTH,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData, FOLDERID_ProgramFiles,
    FOLDERID_RoamingAppData, FOLDERID_Screenshots, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
    SHOpenFolderAndSelectItems, SHParseDisplayName,
};
use windows::core::{GUID, HSTRING, PWSTR};

/// The folder that is used without `--folder`. None if the system does not say where.
pub fn usual() -> Option<PathBuf> {
    let base = local_app_data().ok()?;
    Some(base.join("Farpane"))
}

/// Where versions up to 27 December 2026 had the saved Macs.
pub fn former() -> Option<PathBuf> {
    let base = roaming_app_data().ok()?;
    Some(base.join("Farpane"))
}

/// All the folders that may hold the user's own Macs.
pub fn real() -> Vec<PathBuf> {
    usual().into_iter().chain(former()).collect()
}

/// The full name of a folder, also of one that is not there.
pub fn full(folder: &Path) -> Option<PathBuf> {
    let full = folder.canonicalize();
    full.or_else(|_| std::path::absolute(folder)).ok()
}

/// Windows takes names in either case for the same folder.
pub fn in_one_case(name: String) -> String {
    name.to_lowercase()
}

/// The folder that Windows' own screenshots go to. It may not exist yet, or not be there
/// now. There is no other one in its place, as that could be shared with others.
pub fn screenshots() -> anyhow::Result<PathBuf> {
    folder(&FOLDERID_Screenshots).context("Windows did not say where screenshots go")
}

/// The folder for what comes from elsewhere, likewise.
pub fn downloads() -> anyhow::Result<PathBuf> {
    folder(&FOLDERID_Downloads).context("Windows did not say where downloads go")
}

/// Where programs keep what is their own, for this account on this PC.
pub fn local_app_data() -> anyhow::Result<PathBuf> {
    folder(&FOLDERID_LocalAppData).context("Windows did not say where programs keep their files")
}

/// The same for what can follow the user to other PCs. Farpane had its settings there.
pub fn roaming_app_data() -> anyhow::Result<PathBuf> {
    folder(&FOLDERID_RoamingAppData).context("Windows did not say where settings are")
}

/// Where programs for all users are installed, which takes an administrator.
pub fn program_files() -> anyhow::Result<PathBuf> {
    folder(&FOLDERID_ProgramFiles).context("Windows did not say where programs are")
}

/// The name of the package that this Farpane is in, as the one from the Microsoft Store is.
/// It stays the same with every version. None for any other copy.
pub fn package() -> Option<String> {
    // With the zero at its end.
    let mut name = [0; PACKAGE_FAMILY_NAME_MAX_LENGTH as usize + 1];
    let mut long = name.len() as u32;
    // SAFETY: `long` is the room in `name`, both outlive the call, and Windows writes no
    // more than that.
    let said =
        unsafe { GetCurrentPackageFamilyName(&raw mut long, Some(PWSTR(name.as_mut_ptr()))) };
    (said == ERROR_SUCCESS).then(|| {
        let end = name.iter().position(|unit| *unit == 0);
        String::from_utf16_lossy(&name[..end.unwrap_or(name.len())])
    })
}

/// What starts the Farpane in this `package` as itself, in every version. Its own path
/// starts it outside the package, as another copy. `installer/store` gives it the name.
pub fn alias(package: &str) -> anyhow::Result<PathBuf> {
    let names = local_app_data()?.join(r"Microsoft\WindowsApps");
    Ok(names.join(package).join("farpane.exe"))
}

/// Where a save dialog for a document starts. Empty if Windows does not say.
pub fn documents() -> PathBuf {
    folder(&FOLDERID_Documents).unwrap_or_default()
}

/// The kind of a failure to show a file that may go into a log.
pub fn code(error: &windows::core::Error) -> windows::core::HRESULT {
    error.code()
}

fn folder(id: &GUID) -> anyhow::Result<PathBuf> {
    // SAFETY: Windows returns a terminated string that is ours to free. It is copied
    // before that, and nothing uses it after.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None)?;
        let copied = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(copied?.into())
    }
}

/// Open the folder of this file in Explorer, with the file selected. It can take a
/// while, and needs a thread that uses COM for nothing else. GPUI's own way writes the
/// path to the log if it fails, and keeps some memory each time.
pub fn show(path: &Path) -> windows::core::Result<()> {
    let name = HSTRING::from(path);
    let mut item = ptr::null_mut();
    // SAFETY: COM is started on this thread first, and ended here. `name` outlives
    // the calls. Windows gives an item that is ours to free, or none. It names the file
    // whole, so there is no list of others in its folder. Nothing uses it after.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let shown = SHParseDisplayName(&name, None, &raw mut item, 0, None)
            .and_then(|()| SHOpenFolderAndSelectItems(item, None, 0));
        CoTaskMemFree(Some(item.cast()));
        CoUninitialize();
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_says_where_its_folders_are() {
        assert!(screenshots().unwrap().is_absolute());
        assert!(downloads().unwrap().is_absolute());
        assert!(documents().is_absolute());
        assert!(program_files().unwrap().is_absolute());
        assert!(local_app_data().unwrap().is_absolute());
        assert!(roaming_app_data().unwrap().is_absolute());
    }

    #[test]
    fn a_program_that_is_only_a_file_is_in_no_package() {
        assert_eq!(package(), None);
    }

    #[test]
    fn a_file_that_is_gone_is_not_shown() {
        let gone = std::env::temp_dir()
            .join("farpane no such folder")
            .join("ä b.png");
        assert!(show(&gone).is_err());
    }
}
