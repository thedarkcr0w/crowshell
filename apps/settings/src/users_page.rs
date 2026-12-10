//! Settings > Users.

use crow_win32::Win;

use crate::page::{Group, Note, Source};

pub struct UsersPage {}

impl UsersPage {
    pub fn new(_win: Option<Win>) -> Self {
        Self {}
    }
}

impl Source for UsersPage {
    fn groups(&mut self) -> Vec<Group> {
        Vec::new()
    }

    fn click(&mut self, _id: usize, _win: Win) -> Note {
        None
    }
}
