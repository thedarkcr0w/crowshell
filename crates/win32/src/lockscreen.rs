//! The picture of the lock screen and the signed-in account's own picture. Blocking: worker
//! threads with COM only.
//!
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.system.userprofile.lockscreen>
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.system.userprofile.userinformation>

use std::path::PathBuf;

use windows::Storage::StorageFile;
use windows::System::UserProfile::{
    AccountPictureKind, LockScreen, SetAccountPictureResult, UserInformation,
};
use windows::core::HSTRING;

/// The file of the lock screen's picture, where Windows knows one.
pub fn picture() -> Option<PathBuf> {
    let uri = LockScreen::OriginalImageFile().ok()?;
    let path = uri.Path().ok()?.to_string_lossy();
    let path = path.trim_start_matches('/').replace('/', "\\");
    let path = PathBuf::from(unescaped(&path));
    path.is_file().then_some(path)
}

/// "%20" and the like as what they stand for. (Pure; unit tested.)
fn unescaped(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(v) if b == b'%' => {
                out.push(v);
                i += 3;
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn file(path: &str) -> crate::Result<StorageFile> {
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()
}

/// Shows a picture on the lock screen (and, where Windows shows it there, on the sign-in
/// screen).
pub fn set_picture(path: &str) -> crate::Result<()> {
    LockScreen::SetImageFileAsync(&file(path)?)?.join()
}

/// The account's own picture, as Windows keeps it.
pub fn account_picture() -> Option<PathBuf> {
    let f = UserInformation::GetAccountPicture(AccountPictureKind::LargeImage).ok()?;
    let p = PathBuf::from(f.Path().ok()?.to_string_lossy());
    p.is_file().then_some(p)
}

/// Windows lets programs change the account's picture.
pub fn account_picture_changes() -> bool {
    UserInformation::AccountPictureChangeEnabled().unwrap_or(false)
}

pub fn set_account_picture(path: &str) -> Result<(), String> {
    let set = || UserInformation::SetAccountPictureAsync(&file(path)?)?.join();
    match set() {
        Ok(SetAccountPictureResult::Success) => Ok(()),
        Ok(SetAccountPictureResult::ChangeDisabled) => {
            Err("Windows doesn't let programs change it".into())
        }
        Ok(
            SetAccountPictureResult::LargeOrDynamicError | SetAccountPictureResult::FileSizeError,
        ) => Err("The picture is too big".into()),
        Ok(_) => Err("Windows didn't take it".into()),
        Err(e) => Err(e.message()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses_of_files() {
        assert_eq!(
            unescaped("C:/My%20Pictures/a%C3%A4.jpg"),
            "C:/My Pictures/aä.jpg"
        );
        assert_eq!(unescaped("100%"), "100%");
        assert_eq!(unescaped("%zz"), "%zz");
    }

    /// Reads only.
    #[test]
    #[ignore]
    fn reads_this_user() {
        let _com = crate::com::init_mta().unwrap();
        println!("{:?}", LockScreen::OriginalImageFile().map(|u| u.Path()));
        println!("{:?} {:?}", picture(), account_picture());
        println!("{:?}", UserInformation::AccountPictureChangeEnabled());
    }
}
