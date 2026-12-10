//! Settings > Saved passwords.

use crow_win32::Win;

use crate::page::{Group, Note, Source};

pub struct PasswordsPage {}

impl PasswordsPage {
    pub fn new(_win: Option<Win>) -> Self {
        Self {}
    }
}

impl Source for PasswordsPage {
    fn groups(&mut self) -> Vec<Group> {
        Vec::new()
    }

    fn click(&mut self, _id: usize, _win: Win) -> Note {
        None
    }
}
