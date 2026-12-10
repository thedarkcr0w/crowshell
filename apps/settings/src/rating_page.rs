//! Settings > Experience Index.

use crow_win32::Win;

use crate::page::{Group, Note, Source};

pub struct RatingPage {}

impl RatingPage {
    pub fn new(_win: Option<Win>) -> Self {
        Self {}
    }
}

impl Source for RatingPage {
    fn groups(&mut self) -> Vec<Group> {
        Vec::new()
    }

    fn click(&mut self, _id: usize, _win: Win) -> Note {
        None
    }
}
