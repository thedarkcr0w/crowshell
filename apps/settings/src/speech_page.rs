//! Settings > Speech: the voices that read text aloud, those of Windows (Narrator, Store
//! apps) and those of desktop programs (SAPI 5), which of them reads and how fast, Narrator,
//! and the languages speech is understood in (`crow_win32::speech`).

use crow_win32::speech::{self, Set, Voices};
use crow_win32::{Win, access, elevated};

use crate::page::{Group, Note, Reply, Row, Source, Tone, Worker, button, choice};

const SAMPLE: &str = "Hello. This is how I sound when I read to you.";
/// How fast: what SAPI calls it (-10 to 10), and people.
const RATES: [(i32, &str); 5] = [
    (-6, "Slowest"),
    (-3, "Slow"),
    (0, "Normal"),
    (3, "Fast"),
    (6, "Fastest"),
];
const SETS: [(Set, &str, &str); 2] = [
    (
        Set::Windows,
        "Voices of Windows",
        "For apps from the Store, and for Narrator until it is told to use another one.",
    ),
    (
        Set::Programs,
        "Voices for programs",
        "For programs of the desktop that read aloud (SAPI 5).",
    ),
];

const NARRATE: usize = 1;
const AT_SIGN_IN: usize = 2;
/// Each set has a hundred: its rates from [`RATE`], its voices' buttons from [`LISTEN`] and
/// [`USE`].
const SET: usize = 100;
const RATE: usize = 0;
const LISTEN: usize = 20;
const USE: usize = 60;
const MOST: usize = 40;

type Recognized = Result<(Vec<String>, Vec<String>), String>;

enum Found {
    /// The voices of a set.
    Voices(usize, Result<Voices, String>),
    Languages(Recognized),
    /// It was said.
    Said(Option<String>),
    /// Something was changed.
    Changed(Option<String>),
}

pub struct SpeechPage {
    worker: Worker<Found>,
    /// Reading a sample aloud takes as long as it takes.
    speaker: Worker<Found>,
    voices: [Option<Result<Voices, String>>; 2],
    languages: Option<Recognized>,
    /// The voice that is speaking: its set, and which one.
    speaking: Option<(usize, usize)>,
}

fn read(r: &Reply<Found>) {
    for (n, (set, ..)) in SETS.iter().enumerate() {
        r.send(Found::Voices(
            n,
            speech::voices(*set).map_err(|e| e.message()),
        ));
    }
    r.send(Found::Languages(
        speech::recognized().map_err(|e| e.message()),
    ));
}

impl SpeechPage {
    pub fn new(win: Option<Win>) -> Self {
        let mut p = Self {
            worker: Worker::new(win),
            speaker: Worker::new(win),
            voices: [None, None],
            languages: None,
            speaking: None,
        };
        p.worker.run(read);
        p
    }

    fn take(&mut self) -> Note {
        let mut note = None;
        let mut found = self.worker.take();
        found.extend(self.speaker.take());
        for f in found {
            match f {
                Found::Voices(n, v) => self.voices[n] = Some(v),
                Found::Languages(l) => self.languages = Some(l),
                Found::Said(e) => {
                    self.speaking = None;
                    note = e.map(|e| (format!("It can't be heard: {e}"), true));
                }
                Found::Changed(e) => {
                    note = e.map(|e| (format!("Not changed: {e}"), true));
                }
            }
        }
        note
    }

    fn set_group(&self, n: usize) -> Group {
        let (_, title, about) = SETS[n];
        let base = (n + 1) * SET;
        let mut rows = Vec::new();
        match &self.voices[n] {
            None => rows.push(Row::new('\u{E720}', "Reading\u{2026}", "")),
            Some(Err(e)) => rows.push(
                Row::new('\u{E783}', "The voices can't be read", e.clone()).tone(Tone::Danger),
            ),
            Some(Ok(v)) if v.voices.is_empty() => {
                rows.push(Row::new('\u{E720}', "There are no voices", ""));
            }
            Some(Ok(v)) => {
                for (i, voice) in v.voices.iter().take(MOST).enumerate() {
                    let sub = match voice.gender.as_str() {
                        "" => voice.language.clone(),
                        g => format!("{} \u{B7} {}", voice.language, g.to_lowercase()),
                    };
                    let label = if self.speaking == Some((n, i)) {
                        "Speaking\u{2026}"
                    } else {
                        "Listen"
                    };
                    let reads = if voice.default { "Reads" } else { "Use" };
                    rows.push(Row::new('\u{E720}', voice.name.clone(), sub).with(vec![
                        button(label, base + LISTEN + i),
                        choice(reads, voice.default, base + USE + i),
                    ]));
                }
                let rates = RATES
                    .iter()
                    .enumerate()
                    .map(|(i, (_, label))| {
                        let on = nearest(v.rate) == i;
                        choice(*label, on, base + RATE + i)
                    })
                    .collect();
                let row = Row::new(
                    '\u{E916}',
                    "How fast they read",
                    "Unless a program has a speed of its own",
                );
                rows.push(row.with(rates));
            }
        }
        Group::new(title, rows).about(about)
    }

    fn understood(&self) -> Group {
        let list = |v: &[String]| match v {
            [] => "None".to_string(),
            v => v.join(", "),
        };
        let rows = match &self.languages {
            None => vec![Row::new('\u{E721}', "Reading\u{2026}", "")],
            Some(Err(e)) => vec![
                Row::new('\u{E783}', "Windows doesn't say which", e.clone()).tone(Tone::Warning),
            ],
            Some(Ok((dictation, commands))) => vec![
                Row::new('\u{E8D2}', "Dictation", list(dictation)),
                Row::new('\u{E756}', "Spoken commands", list(commands)),
            ],
        };
        Group::new("Languages it understands", rows).about(
            "More languages and voices come with Windows' language packs, which Windows Update \
             installs.",
        )
    }
}

/// The rate nearest to one.
fn nearest(rate: i32) -> usize {
    (0..RATES.len())
        .min_by_key(|i| (RATES[*i].0 - rate).abs())
        .unwrap_or_default()
}

impl Source for SpeechPage {
    fn refresh(&mut self) {
        self.worker.run(read);
    }

    fn woke(&mut self) -> Note {
        self.take()
    }

    fn groups(&mut self) -> Vec<Group> {
        self.take();
        let on = access::starts_at_sign_in("Narrator");
        let narrator = vec![
            Row::new(
                '\u{E7F3}',
                "Narrator",
                "Reads out what is on the screen; Ctrl+Windows+Enter stops it",
            )
            .with(vec![button("Start", NARRATE)]),
            Row::new(
                '\u{E7F3}',
                "Narrator from the start",
                "When you sign in, and on the sign-in screen",
            )
            .switched(on, AT_SIGN_IN),
        ];
        vec![
            self.set_group(0),
            self.set_group(1),
            Group::new("Reading the screen", narrator),
            self.understood(),
        ]
    }

    fn click(&mut self, id: usize, _: Win) -> Note {
        let said = |r: crow_win32::Result<()>| {
            r.err()
                .map(|e| (format!("It didn't work: {}", e.message()), true))
        };
        match id {
            NARRATE => {
                let exe = elevated::system32("narrator.exe");
                return said(crow_win32::shell::run(&exe, ""));
            }
            AT_SIGN_IN => {
                let on = !access::starts_at_sign_in("Narrator");
                return said(access::set_starts_at_sign_in("Narrator", on));
            }
            _ => {}
        }
        let n = (id / SET).checked_sub(1)?;
        let set = SETS.get(n)?.0;
        let v = self.voices[n].as_ref()?.as_ref().ok()?;
        let changed = |r: &Reply<Found>, e: crow_win32::Result<()>| {
            r.send(Found::Changed(e.err().map(|e| e.message())));
            read(r);
        };
        match id % SET {
            i if i >= USE => {
                let voice = v.voices.get(i - USE)?.id.clone();
                self.worker
                    .then(move |r| changed(r, speech::set_default(set, &voice)));
            }
            i if i >= LISTEN => {
                if self.speaking.is_some() {
                    return None; // one after the other
                }
                let (voice, rate) = (v.voices.get(i - LISTEN)?.id.clone(), v.rate);
                self.speaking = Some((n, i - LISTEN));
                self.speaker.then(move |r| {
                    let e = speech::say(set, &voice, rate, SAMPLE);
                    r.send(Found::Said(e.err().map(|e| e.message())));
                });
            }
            i => {
                let rate = RATES.get(i - RATE)?.0;
                self.worker
                    .then(move |r| changed(r, speech::set_rate(set, rate)));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(RATES[nearest(0)].1, "Normal");
        assert_eq!(RATES[nearest(10)].1, "Fastest");
        assert_eq!(RATES[nearest(-2)].1, "Slow");
        const { assert!(LISTEN + MOST <= USE && USE + MOST <= SET) }
    }
}
