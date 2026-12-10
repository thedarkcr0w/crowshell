//! Spelling: words that are wrong are underlined. The dictionary is asked on a thread of its
//! own, a row of text at a time, and what it said is remembered as long as the row stays as it
//! is.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::mpsc::{Receiver, Sender, channel};

use crow_win32::Win;
use crow_win32::spell::{Spelling, language_name, languages};

pub enum Answer {
    /// The languages there are, as Windows names them and as people do; the one that is used.
    Ready(Vec<(String, String)>, String),
    Wrong(u64, Vec<Range<usize>>),
    /// What a word could have been.
    Instead(String, Vec<String>),
    /// A word is right from now on.
    Learned,
    Failed(String),
}

enum Ask {
    Row(u64, String),
    Instead(String),
    Add(String),
    Ignore(String),
}

pub struct Speller {
    /// The language that was asked for; empty for the user's own.
    pub language: String,
    pub languages: Vec<(String, String)>,
    ask: Sender<Ask>,
    answers: Receiver<Answer>,
    /// What is wrong in rows of text; `None` until the dictionary said so.
    rows: HashMap<u64, Option<Vec<Range<usize>>>>,
}

fn key(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// What the thread does: answers until nobody asks any more.
fn serve(language: &str, asked: &Receiver<Ask>, tell: impl Fn(Answer)) {
    let _com = crow_win32::com::init_mta();
    let all = languages();
    let Some(used) = all.iter().find(|l| *l == language).or(all.first()) else {
        return tell(Answer::Failed("Windows has no dictionary".into()));
    };
    let s = match Spelling::new(used) {
        Ok(s) => s,
        Err(e) => return tell(Answer::Failed(e.message().trim().to_string())),
    };
    let named = all.iter().map(|l| (l.clone(), language_name(l))).collect();
    tell(Answer::Ready(named, used.clone()));
    while let Ok(a) = asked.recv() {
        tell(match a {
            Ask::Row(k, text) => Answer::Wrong(k, s.wrong(&text)),
            Ask::Instead(w) => {
                let v = s.suggest(&w, 6);
                Answer::Instead(w, v)
            }
            Ask::Add(w) => match s.add(&w) {
                Ok(()) => Answer::Learned,
                Err(e) => Answer::Failed(e.message().trim().to_string()),
            },
            Ask::Ignore(w) => {
                let _ = s.ignore(&w);
                Answer::Learned
            }
        });
    }
}

impl Speller {
    /// `win` is told (`crow_ui::app::READY`) when there are answers.
    pub fn start(language: &str, win: Option<Win>) -> Self {
        let (ask, asked) = channel();
        let (tell, answers) = channel();
        let lang = language.to_string();
        let spawned = std::thread::Builder::new()
            .name("spelling".into())
            .spawn(move || {
                serve(&lang, &asked, |a| {
                    if tell.send(a).is_ok()
                        && let Some(w) = win
                    {
                        w.post(crow_ui::app::READY, 0, 0);
                    }
                });
            });
        if let Err(e) = spawned {
            eprintln!("spelling not started: {e}");
        }
        Self {
            language: language.into(),
            languages: Vec::new(),
            ask,
            answers,
            rows: HashMap::new(),
        }
    }

    /// The wrong words of a row, as far as they are known.
    pub fn wrong(&mut self, text: &str) -> &[Range<usize>] {
        if self.rows.len() > 4000 {
            self.rows.clear();
        }
        let k = key(text);
        let ask = &self.ask;
        let row = self.rows.entry(k).or_insert_with(|| {
            if !text.chars().any(char::is_alphabetic) {
                return Some(Vec::new());
            }
            let _ = ask.send(Ask::Row(k, text.into()));
            None
        });
        row.as_deref().unwrap_or_default()
    }

    pub fn instead(&self, word: &str) {
        let _ = self.ask.send(Ask::Instead(word.into()));
    }

    pub fn add(&self, word: &str) {
        let _ = self.ask.send(Ask::Add(word.into()));
    }

    pub fn ignore(&self, word: &str) {
        let _ = self.ask.send(Ask::Ignore(word.into()));
    }

    /// Takes the next answer; what is wrong in rows is dealt with here.
    pub fn answer(&mut self) -> Option<Answer> {
        let a = self.answers.try_recv().ok()?;
        match &a {
            Answer::Ready(all, used) => {
                self.languages = all.clone();
                self.language = used.clone();
            }
            Answer::Wrong(k, v) => {
                self.rows.insert(*k, Some(v.clone()));
            }
            Answer::Learned => self.rows.clear(),
            Answer::Instead(..) | Answer::Failed(_) => {}
        }
        Some(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn asks_once_and_remembers() {
        let mut s = Speller::start("en-US", None);
        assert!(s.wrong("teh cat").is_empty());
        assert!(s.wrong("teh cat").is_empty());
        assert!(s.wrong("1 + 2 = 3").is_empty());
        let start = Instant::now();
        let mut wrong = 0;
        while wrong == 0 && start.elapsed() < Duration::from_secs(10) {
            match s.answer() {
                Some(Answer::Wrong(..)) => wrong += 1,
                Some(Answer::Failed(_)) => return, // no dictionary here
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        assert_eq!(wrong, 1);
        if s.language == "en-US" {
            assert_eq!(
                s.wrong("teh cat").to_vec(),
                vec![std::ops::Range { start: 0, end: 3 }]
            );
        }
    }
}
