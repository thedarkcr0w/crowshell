//! Voices that read text aloud, and the languages speech is understood in. Blocking: worker
//! threads only.
//!
//! There are two sets of voices: those of SAPI 5, for desktop programs, and Windows' own
//! (OneCore), for Narrator and Store apps. Both are SAPI token categories with the same
//! values; what is chosen is kept for the user.
//!
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/ms718832(v=vs.85)> (ISpObjectTokenCategory)
//! - <https://learn.microsoft.com/en-us/previous-versions/windows/desktop/ms723614(v=vs.85)> (ISpVoice)
//! - <https://learn.microsoft.com/en-us/uwp/api/windows.media.speechrecognition.speechrecognizer>

use windows::Globalization::Language;
use windows::Media::SpeechRecognition::SpeechRecognizer;
use windows::Win32::Globalization::{
    GetLocaleInfoEx, LCIDToLocaleName, LOCALE_SLOCALIZEDDISPLAYNAME,
};
use windows::Win32::Media::Speech::{
    ISpObjectToken, ISpObjectTokenCategory, ISpVoice, SPCAT_VOICES, SPDKL_CurrentUser, SPF_ASYNC,
    SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SPVOICECATEGORY_TTSRATE, SpObjectTokenCategory, SpVoice,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{PCWSTR, PWSTR, w};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Set {
    /// Narrator and Store apps.
    Windows,
    /// Desktop programs (SAPI 5).
    Programs,
}

impl Set {
    /// `SPCAT_VOICES` of sapi.h; the first one is the same in the Windows SDK's OneCore part
    /// of it.
    fn category(self) -> PCWSTR {
        match self {
            Set::Windows => w!("HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech_OneCore\\Voices"),
            Set::Programs => SPCAT_VOICES,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Voice {
    pub id: String,
    pub name: String,
    /// "English (United States)".
    pub language: String,
    pub gender: String,
    pub default: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Voices {
    pub voices: Vec<Voice>,
    /// How fast they read: -10 to 10.
    pub rate: i32,
}

/// Takes over a string COM allocated.
fn taken(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string of the task allocator's, freed once.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// A language's name, in the user's own.
fn language_of(tag: &str) -> Option<String> {
    let tag = crate::wide(tag);
    let mut b = [0u16; 128];
    // SAFETY: a NUL-terminated name; the buffer's size is passed with it.
    let n = unsafe {
        GetLocaleInfoEx(
            PCWSTR(tag.as_ptr()),
            LOCALE_SLOCALIZEDDISPLAYNAME,
            Some(&mut b),
        )
    };
    (n > 1).then(|| String::from_utf16_lossy(&b[..n as usize - 1]))
}

/// SAPI's language ids are hexadecimal, several with semicolons between.
fn language(ids: &str) -> String {
    let Some(id) = ids
        .split(';')
        .next()
        .and_then(|i| u32::from_str_radix(i.trim(), 16).ok())
    else {
        return String::new();
    };
    let mut b = [0u16; 85];
    // SAFETY: the buffer's size is passed with it.
    let n = unsafe { LCIDToLocaleName(id, Some(&mut b), 0) };
    let tag = String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize]);
    language_of(&tag).unwrap_or(tag)
}

fn category(set: Set) -> crate::Result<ISpObjectTokenCategory> {
    // SAFETY: plain COM calls with constant strings.
    unsafe {
        let c: ISpObjectTokenCategory = CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
        c.SetId(set.category(), false)?;
        Ok(c)
    }
}

fn tokens(c: &ISpObjectTokenCategory) -> crate::Result<Vec<ISpObjectToken>> {
    let mut v = Vec::new();
    // SAFETY: plain COM calls; the out-pointers outlive them.
    unsafe {
        let e = c.EnumTokens(PCWSTR::null(), PCWSTR::null())?;
        loop {
            let mut t = None;
            if e.Next(1, &mut t, None).is_err() {
                break;
            }
            match t {
                Some(t) => v.push(t),
                None => break,
            }
        }
    }
    Ok(v)
}

/// The voices of a set, by language and name.
pub fn voices(set: Set) -> crate::Result<Voices> {
    let c = category(set)?;
    let mut found = Voices::default();
    // SAFETY: plain COM calls; strings are freed by `taken`; the rate is written to a local.
    unsafe {
        let default = c.GetDefaultTokenId().map(taken).unwrap_or_default();
        for t in tokens(&c)? {
            let id = t.GetId().map(taken).unwrap_or_default();
            let attributes = t.OpenKey(w!("Attributes"));
            let get = |name| {
                let a = attributes.as_ref().ok()?;
                a.GetStringValue(name).ok().map(taken)
            };
            let name = get(w!("Name"))
                .or_else(|| t.GetStringValue(PCWSTR::null()).ok().map(taken))
                .unwrap_or_default();
            found.voices.push(Voice {
                name,
                language: language(&get(w!("Language")).unwrap_or_default()),
                gender: get(w!("Gender")).unwrap_or_default(),
                default: id.eq_ignore_ascii_case(&default),
                id,
            });
        }
        let mut rate = 0u32;
        if let Ok(k) = c.GetDataKey(SPDKL_CurrentUser)
            && k.GetDWORD(SPVOICECATEGORY_TTSRATE, &mut rate).is_ok()
        {
            found.rate = (rate as i32).clamp(-10, 10);
        }
    }
    found
        .voices
        .sort_by(|a, b| (&a.language, &a.name).cmp(&(&b.language, &b.name)));
    Ok(found)
}

/// Makes a voice the one its set reads with.
pub fn set_default(set: Set, id: &str) -> crate::Result<()> {
    let id = crate::wide(id);
    // SAFETY: a NUL-terminated string that outlives the call.
    unsafe { category(set)?.SetDefaultTokenId(PCWSTR(id.as_ptr())) }
}

/// How fast a set reads, -10 to 10.
pub fn set_rate(set: Set, rate: i32) -> crate::Result<()> {
    // SAFETY: plain COM calls.
    unsafe {
        category(set)?
            .GetDataKey(SPDKL_CurrentUser)?
            .SetDWORD(SPVOICECATEGORY_TTSRATE, rate.clamp(-10, 10) as u32)
    }
}

/// Says `text` with a voice, and returns when it is said (or after half a minute).
pub fn say(set: Set, id: &str, rate: i32, text: &str) -> crate::Result<()> {
    let token = tokens(&category(set)?)?.into_iter().find(|t| {
        // SAFETY: a plain COM call; the string is freed by `taken`.
        unsafe { t.GetId() }.is_ok_and(|p| taken(p).eq_ignore_ascii_case(id))
    });
    let Some(token) = token else {
        return Err(crate::Error::empty());
    };
    let text = crate::wide(text);
    // SAFETY: plain COM calls; the text outlives them, as it is waited for or purged.
    unsafe {
        let v: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL)?;
        v.SetVoice(&token)?;
        v.SetRate(rate.clamp(-10, 10))?;
        v.Speak(
            PCWSTR(text.as_ptr()),
            (SPF_ASYNC.0 | SPF_IS_NOT_XML.0) as u32,
            None,
        )?;
        let r = v.WaitUntilDone(30_000);
        let _ = v.Speak(PCWSTR::null(), SPF_PURGEBEFORESPEAK.0 as u32, None);
        r
    }
}

/// The languages speech is understood in: for dictating, and (more of them) for commands.
pub fn recognized() -> crate::Result<(Vec<String>, Vec<String>)> {
    fn name(l: &Language) -> Option<String> {
        let tag = l.LanguageTag().ok()?.to_string_lossy();
        Some(language_of(&tag).unwrap_or(tag))
    }
    let names = |v: &mut dyn Iterator<Item = Language>| v.filter_map(|l| name(&l)).collect();
    Ok((
        names(&mut SpeechRecognizer::SupportedTopicLanguages()?.into_iter()),
        names(&mut SpeechRecognizer::SupportedGrammarLanguages()?.into_iter()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        assert!(!language("409").is_empty());
        assert_eq!(language("409;9"), language("409"));
        assert_eq!(language(""), "");
    }

    /// Lists this PC's voices (changes nothing, says nothing).
    #[test]
    #[ignore]
    fn lists_voices() {
        let _com = crate::com::init_mta();
        for set in [Set::Windows, Set::Programs] {
            println!("{set:?}: {:#?}", voices(set));
        }
        println!("{:?}", recognized());
        assert!(!voices(Set::Programs).unwrap().voices.is_empty());
    }
}
