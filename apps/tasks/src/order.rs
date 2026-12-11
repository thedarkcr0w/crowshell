//! How the lists were sorted last, one for each page, as Tasks finds them again
//! (`tasks.sort` in settings.ini: "processes:memory:down, services:1:up").

use crate::view::{Page, Sort};
use crate::{Model, columns};

/// What a column is called in the settings.
fn name_of(s: Sort) -> &'static str {
    match s {
        Sort::Name => "name",
        Sort::Publisher => "publisher",
        Sort::Started => "started",
        Sort::Description => "description",
        s => columns::id_of(s).unwrap_or("name"),
    }
}

fn from_name(page: Page, name: &str) -> Option<Sort> {
    let s = match name {
        "name" => Sort::Name,
        "publisher" => Sort::Publisher,
        "started" => Sort::Started,
        "description" => Sort::Description,
        n => columns::from_id(n)?,
    };
    // Only Details reads those.
    (page == Page::Details || !matches!(s, Sort::Extra(_))).then_some(s)
}

/// What is kept of `page`: the column's name, and whether the largest comes first.
fn of(all: &str, page: Page) -> Option<(&str, bool)> {
    all.split(',').find_map(|one| {
        let mut parts = one.trim().split(':');
        let (p, name, way) = (parts.next()?, parts.next()?, parts.next()?);
        (p == page.key()).then_some((name, way == "down"))
    })
}

/// `all` with what is kept of `page` changed.
fn with(all: &str, page: Page, name: &str, down: bool) -> String {
    let way = if down { "down" } else { "up" };
    let mine = format!("{}:", page.key());
    let others = all.split(',').map(str::trim);
    let mut v: Vec<String> = others
        .filter(|o| !o.is_empty() && !o.starts_with(&mine))
        .map(String::from)
        .collect();
    v.push(format!("{mine}{name}:{way}"));
    v.join(", ")
}

impl Model {
    /// How the list of `page` was sorted last, or comes.
    pub fn order_of(&self, page: Page) -> (Sort, bool) {
        let kept = of(&self.settings.tasks_sort, page)
            .and_then(|(name, down)| Some((from_name(page, name)?, down)));
        // Each page has its own natural order.
        kept.unwrap_or(match page {
            Page::AppHistory => (Sort::CpuTime, true),
            Page::Details => (Sort::Name, false),
            Page::Users => (Sort::Memory, true),
            _ => (Sort::Cpu, true),
        })
    }

    /// The table of Services or Startup as it was sorted last.
    pub fn order_table(&mut self) {
        let Some((name, down)) = of(&self.settings.tasks_sort, self.page) else {
            return;
        };
        if let Ok(col) = name.parse()
            && let Some(t) = self.sys_table_mut()
        {
            t.set_order(col, down);
        }
    }

    /// Remembers how the page that shows is sorted now.
    pub fn keep_order(&mut self) {
        let (name, down) = match self.sys_table_mut() {
            Some(t) => {
                let (col, down) = t.order();
                (col.to_string(), down)
            }
            None => (name_of(self.sort).to_string(), self.descending),
        };
        // Read again first: another CrowShell program may have saved since.
        let mut s = crow_config::Settings::load();
        s.tasks_sort = with(&s.tasks_sort, self.page, &name, down);
        if let Err(e) = s.save() {
            self.status = Some(format!("Can't save settings: {e}"));
        }
        self.settings = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_page_keeps_its_own_order() {
        let all = with("", Page::Processes, "memory", true);
        let all = with(&all, Page::Services, "1", false);
        assert_eq!(all, "processes:memory:down, services:1:up");
        let all = with(&all, Page::Processes, "name", false);
        assert_eq!(of(&all, Page::Processes), Some(("name", false)));
        assert_eq!(of(&all, Page::Services), Some(("1", false)));
        assert_eq!(of(&all, Page::Users), None);
        for bad in ["processes", "processes:", ":::", ",,", "processes:x"] {
            assert_eq!(of(bad, Page::Processes), None, "{bad}");
        }
    }

    #[test]
    fn columns_come_back_as_what_they_were() {
        use Sort::*;
        for s in [
            Name,
            Pid,
            Status,
            Cpu,
            Memory,
            Disk,
            Gpu,
            Threads,
            Handles,
            Publisher,
            User,
            Description,
            CpuTime,
            DiskRead,
            DiskWritten,
            Started,
        ] {
            assert_eq!(from_name(Page::Processes, name_of(s)), Some(s));
        }
        let e = Extra(columns::Extra::Gdi);
        assert_eq!(from_name(Page::Details, name_of(e)), Some(e));
        assert_eq!(from_name(Page::Processes, name_of(e)), None);
        assert_eq!(from_name(Page::Details, "nonsense"), None);
    }
}
