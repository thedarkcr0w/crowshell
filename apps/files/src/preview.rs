//! The preview pane: a large thumbnail (or icon) of the selected item with its details, the
//! first lines of text files, image dimensions, and what a folder holds. Read when the
//! selection changes; the thumbnail comes from the thumbnail worker.
//!
//! Where Windows has a preview handler for a kind of file that this pane shows nothing better
//! of (a font, a document, mail, a song: not pictures, text it reads or folders), the handler
//! draws the file in a larger part of the pane ([`rich_area`]), as in Explorer's preview pane:
//! `crow_win32::previewhost`, in a window of its own that the window places there. Until it
//! has drawn, and where it fails, this pane's own preview stays.

use std::path::{Path, PathBuf};

use crow_render::{Align, Canvas, Color, Image, Rect, Renderer, TextStyle};
use crow_theme::window::{BORDER, CARD};
use crow_theme::{FAINT, FONT, FONT_ICONS, MUTED, TEXT};

/// Pane width in DIPs.
pub const WIDTH: f32 = 300.0;
/// Thumbnail edge in DIPs.
pub const THUMB: f32 = 240.0;
/// Key prefix of preview thumbnails in the worker's results.
pub const KEY: &str = "preview:";

const TEXT_EXTS: &[&str] = &[
    "txt",
    "md",
    "log",
    "ini",
    "cfg",
    "conf",
    "toml",
    "json",
    "yaml",
    "yml",
    "xml",
    "csv",
    "rs",
    "py",
    "js",
    "ts",
    "tsx",
    "jsx",
    "c",
    "h",
    "cpp",
    "hpp",
    "cs",
    "java",
    "go",
    "rb",
    "php",
    "html",
    "css",
    "scss",
    "sh",
    "ps1",
    "bat",
    "cmd",
    "sql",
    "lua",
    "gitignore",
    "env",
];
const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "webp", "ico", "heic", "heif", "avif", "jxr",
];

/// What the pane shows for one item.
pub struct Info {
    pub path: PathBuf,
    pub name: String,
    pub kind: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub modified: Option<u64>,
    pub created: Option<u64>,
    /// (width, height) in pixels, for images.
    pub dims: Option<(u32, u32)>,
    /// The first lines of a text file.
    pub text: Option<String>,
    /// (folders, files) directly inside; `None` when not readable; capped.
    pub contents: Option<(usize, usize, bool)>,
    pub thumb: Option<Image>,
    /// The thumbnail was asked for and is not back yet.
    pub thumb_pending: bool,
    pub icon: Option<Image>,
    /// Windows' preview handler for it, where it is to show it.
    pub handler: Option<crow_win32::previewhost::Handler>,
    /// The handler was looked for (once: one that let go of the file is not asked again).
    pub looked: bool,
    /// The handler shows it now, in its window over [`rich_area`].
    pub rich: bool,
    /// What the handler showed, as a picture (snapshots).
    pub rich_picture: Option<Image>,
}

/// Room below the handler's part: the name and three facts.
const BELOW: f32 = 14.0 + 44.0 + 3.0 * 38.0;
/// How far the handler's window keeps from the edges of its part, inside its round corners.
pub const INSET: f32 = 4.0;

/// The part of the pane `r` a preview handler draws in (its window is [`INSET`] inside):
/// as tall as there is room for above the name and three facts, at least as the thumbnail.
pub fn rich_area(r: Rect) -> Rect {
    let w = (r.w - 32.0).max(0.0);
    let h = (r.h - 32.0 - BELOW)
        .max(THUMB.min(w))
        .min((r.h - 32.0).max(0.0));
    Rect::new(r.x + 16.0, r.y + 16.0, w, h)
}

/// Whether Windows' preview handler is to show `p` rather than this pane: what it can read
/// itself (a picture, text) it shows better or as well.
pub fn wants_handler(p: &Path) -> bool {
    !is_image(p) && !TEXT_EXTS.contains(&ext(p).as_str())
}

fn ext(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

pub fn is_image(p: &Path) -> bool {
    IMAGE_EXTS.contains(&ext(p).as_str())
}

/// Whether CrowShell can put it on paper by itself.
pub fn prints(p: &Path) -> bool {
    let e = ext(p);
    is_image(p) || e == "rtf" || TEXT_EXTS.contains(&e.as_str())
}

/// Opens the print page: one for all pictures, one for every text.
pub fn print(files: &[std::path::PathBuf]) -> crow_win32::Result<()> {
    let (pictures, texts): (Vec<_>, Vec<_>) = files.iter().partition(|p| is_image(p));
    if !pictures.is_empty() {
        crow_ui::print::files(&pictures)?;
    }
    for t in texts.into_iter().take(10) {
        let file = t.display();
        match ext(t).as_str() {
            "rtf" => crow_ui::print::start("crowshell-write.exe", &format!("--print \"{file}\""))?,
            _ => crow_ui::print::start("crowshell-print.exe", &format!("--text \"{file}\""))?,
        }
    }
    Ok(())
}

/// The first `lines` lines of a small text file (no binary: stops at a NUL byte).
fn text_head(p: &Path, lines: usize) -> Option<String> {
    use std::io::Read;
    let e = ext(p);
    let named = p
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !TEXT_EXTS.contains(&e.as_str()) && !TEXT_EXTS.contains(&named.trim_start_matches('.')) {
        return None;
    }
    let mut buf = vec![0u8; 8192];
    let n = std::fs::File::open(p).ok()?.read(&mut buf).ok()?;
    buf.truncate(n);
    if buf.contains(&0) {
        return None;
    }
    let s = String::from_utf8_lossy(&buf);
    let s = s.trim_start_matches('\u{FEFF}');
    Some(
        s.lines()
            .take(lines)
            .map(|l| l.replace('\t', "    "))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Folders and files directly in `dir`, counting at most 5000 entries.
fn contents(dir: &Path) -> Option<(usize, usize, bool)> {
    let (mut d, mut f) = (0, 0);
    for (i, e) in std::fs::read_dir(dir).ok()?.flatten().enumerate() {
        if i >= 5000 {
            return Some((d, f, true));
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            d += 1;
        } else {
            f += 1;
        }
    }
    Some((d, f, false))
}

fn created(p: &Path) -> Option<u64> {
    use std::os::windows::fs::MetadataExt;
    std::fs::metadata(p).ok().map(|m| m.creation_time())
}

impl Info {
    #[allow(clippy::too_many_arguments)]
    pub fn read(
        path: PathBuf,
        name: String,
        kind: String,
        is_dir: bool,
        size: Option<u64>,
        modified: Option<u64>,
        r: &Renderer,
        icon: Option<Image>,
    ) -> Self {
        let dims = (!is_dir && is_image(&path))
            .then(|| r.file_image_size(&path.to_string_lossy()).ok())
            .flatten();
        Self {
            text: (!is_dir).then(|| text_head(&path, 40)).flatten(),
            contents: is_dir.then(|| contents(&path)).flatten(),
            created: created(&path),
            dims,
            path,
            name,
            kind,
            is_dir,
            size,
            modified,
            thumb: None,
            thumb_pending: false,
            icon,
            handler: None,
            looked: false,
            rich: false,
            rich_picture: None,
        }
    }

    /// Finds Windows' preview handler for it, where one is to show it rather than this pane.
    pub fn look_for_handler(&mut self) {
        self.looked = true;
        if !self.is_dir && wants_handler(&self.path) {
            self.handler = crow_win32::previewhost::handler_for(&self.path);
        }
    }

    pub fn key(&self) -> String {
        format!("{KEY}{}", self.path.to_string_lossy())
    }
}

pub struct Styles {
    name: TextStyle,
    label: TextStyle,
    value: TextStyle,
    mono: TextStyle,
    empty: TextStyle,
    glyph: TextStyle,
}

impl Styles {
    pub fn new(r: &Renderer) -> crow_render::Result<Self> {
        use crow_render::{WEIGHT_NORMAL as N, WEIGHT_SEMIBOLD as S};
        Ok(Self {
            name: r.text_style(FONT, 14.0, S, Align::Leading)?.wrapped()?,
            label: r.text_style(FONT, 11.0, N, Align::Leading)?,
            value: r.text_style(FONT, 12.0, N, Align::Leading)?,
            mono: r
                .text_style("Cascadia Mono", 10.5, N, Align::Leading)?
                .wrapped()?,
            empty: r.text_style(FONT, 12.5, N, Align::Center)?,
            glyph: r.text_style(FONT_ICONS, 40.0, N, Align::Center)?,
        })
    }
}

fn utf16(s: &str) -> Vec<u16> {
    crate::utf16(s)
}

fn date(ft: Option<u64>) -> Option<Vec<u16>> {
    let t = crow_win32::clock::from_file_time(ft?)?;
    let mut s = t.date_short();
    s.extend(utf16("  "));
    s.extend(t.time_short());
    Some(s)
}

/// Draws the pane in `r`. `size_text` formats byte counts like the list does.
pub fn draw(
    c: &mut Canvas<'_>,
    r: Rect,
    info: Option<&Info>,
    st: &Styles,
    size_text: &dyn Fn(u64) -> String,
) {
    c.fill_round_rect(r, 14.0, CARD);
    let Some(i) = info else {
        c.text(
            &utf16("Select a file to preview it"),
            &st.empty,
            Rect::new(r.x, r.y, r.w, r.h),
            FAINT,
        );
        return;
    };
    let x = r.x + 16.0;
    let w = r.w - 32.0;
    // Picture: the thumbnail fitted in a square, else the item's icon; or the handler's
    // window, in a larger part.
    let rich = i.rich || i.rich_picture.is_some();
    let pic = match rich {
        true => rich_area(r),
        false => Rect::new(x, r.y + 16.0, w, THUMB.min(w)),
    };
    c.fill_round_rect(pic, 10.0, Color::rgba(0, 0, 0, 0.18));
    match (&i.thumb, &i.icon) {
        _ if rich => {
            if let Some(p) = &i.rich_picture {
                let inner = Rect::new(
                    pic.x + INSET,
                    pic.y + INSET,
                    pic.w - 2.0 * INSET,
                    pic.h - 2.0 * INSET,
                );
                c.image(p, inner, 1.0);
            }
        }
        (Some(t), _) => {
            let (tw, th) = t.size();
            let (tw, th) = (tw.max(1) as f32, th.max(1) as f32);
            let s = (pic.w / tw).min(pic.h / th);
            let (dw, dh) = (tw * s, th * s);
            c.image(
                t,
                Rect::new(
                    pic.x + (pic.w - dw) / 2.0,
                    pic.y + (pic.h - dh) / 2.0,
                    dw,
                    dh,
                ),
                1.0,
            );
        }
        (None, Some(icon)) => {
            let e = 96.0;
            c.image(
                icon,
                Rect::new(pic.x + (pic.w - e) / 2.0, pic.y + (pic.h - e) / 2.0, e, e),
                1.0,
            );
        }
        (None, None) => {
            let g = if i.is_dir { "\u{E8B7}" } else { "\u{E7C3}" };
            c.text(&utf16(g), &st.glyph, pic, MUTED);
        }
    }
    let mut y = pic.bottom() + 14.0;
    c.text(&utf16(&i.name), &st.name, Rect::new(x, y, w, 40.0), TEXT);
    y += 44.0;
    let mut facts: Vec<(&str, Vec<u16>)> = vec![("Type", utf16(&i.kind))];
    if let Some(s) = i.size {
        facts.push(("Size", utf16(&size_text(s))));
    }
    if let Some((iw, ih)) = i.dims {
        facts.push(("Dimensions", utf16(&format!("{iw} × {ih}"))));
    }
    if let Some((d, f, capped)) = i.contents {
        let plus = if capped { "+" } else { "" };
        facts.push((
            "Contains",
            utf16(&format!("{d}{plus} folders, {f}{plus} files")),
        ));
    }
    if let Some(m) = date(i.modified) {
        facts.push(("Modified", m));
    }
    if let Some(cr) = date(i.created) {
        facts.push(("Created", cr));
    }
    for (label, value) in facts {
        if y + 36.0 > r.bottom() {
            return;
        }
        c.text(&utf16(label), &st.label, Rect::new(x, y, w, 16.0), FAINT);
        c.text(&value, &st.value, Rect::new(x, y + 15.0, w, 18.0), TEXT);
        y += 38.0;
    }
    if let Some(t) = &i.text
        && y + 40.0 < r.bottom()
    {
        c.fill_rect(Rect::new(x, y, w, 1.0), BORDER);
        c.clip(Rect::new(x, y + 8.0, w, r.bottom() - y - 16.0), |c| {
            c.text(
                &utf16(t),
                &st.mono,
                Rect::new(x, y + 8.0, w, r.bottom() - y - 16.0),
                MUTED,
            );
        });
    }
}
