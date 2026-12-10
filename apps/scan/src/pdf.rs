//! Writing a PDF whose pages are JPEG pictures: as little of the format as that takes.
//! (ISO 32000-1: 7.3 objects, 7.5 file structure, 8.9.5 images, `DCTDecode`.)

/// A page: a JPEG file's bytes, its size in pixels, and how many of them are an inch.
#[derive(Clone)]
pub struct Page {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
}

/// The PDF file.
pub fn write(pages: &[Page]) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    // Where each object begins. 1 is the catalog, 2 the list of pages; each page is three:
    // itself, what is drawn on it, and the picture.
    let mut at = Vec::new();
    let mut object = |out: &mut Vec<u8>, body: &str, stream: Option<&[u8]>| {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\n", at.len()).bytes());
        if let Some(s) = stream {
            out.extend(b"stream\n");
            out.extend(s);
            out.extend(b"\nendstream\n");
        }
        out.extend(b"endobj\n");
    };
    object(&mut out, "<< /Type /Catalog /Pages 2 0 R >>", None);
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + 3 * i))
        .collect();
    let list = format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        pages.len()
    );
    object(&mut out, &list, None);
    for (i, p) in pages.iter().enumerate() {
        let n = 3 + 3 * i;
        // In points, of which 72 are an inch.
        let points = |px: u32| f64::from(px) * 72.0 / f64::from(p.dpi.max(1));
        let (w, h) = (points(p.width), points(p.height));
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.2} {h:.2}] /Contents {} 0 R \
             /Resources << /XObject << /P {} 0 R >> >> >>",
            n + 1,
            n + 2
        );
        object(&mut out, &page, None);
        let draw = format!("q {w:.2} 0 0 {h:.2} 0 0 cm /P Do Q");
        let head = format!("<< /Length {} >>", draw.len());
        object(&mut out, &head, Some(draw.as_bytes()));
        let picture = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>",
            p.width,
            p.height,
            p.jpeg.len()
        );
        object(&mut out, &picture, Some(&p.jpeg));
    }
    let table = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", at.len() + 1).bytes());
    for a in &at {
        out.extend(format!("{a:010} 00000 n \n").bytes());
    }
    let end = format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
        at.len() + 1
    );
    out.extend(end.bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_object_is_where_the_table_says() {
        let page = |n: u8| Page {
            jpeg: vec![n; 10],
            width: 850,
            height: 1100,
            dpi: 100,
        };
        let pdf = write(&[page(1), page(2)]);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("/Count 2") && text.contains("[0 0 612.00 792.00]"));
        let find = |what: &[u8]| pdf.windows(what.len()).position(|w| w == what);
        let table = find(b"xref\n").unwrap();
        let lines = String::from_utf8(pdf[table..].to_vec()).unwrap();
        let rows: Vec<&str> = lines.lines().skip(3).take(8).collect();
        for (i, r) in rows.iter().enumerate() {
            let at: usize = r[..10].parse().unwrap();
            let head = format!("{} 0 obj", i + 1);
            assert!(pdf[at..].starts_with(head.as_bytes()), "{r}");
            assert_eq!(r.len(), 19); // and the line's end: 20 bytes
        }
        assert!(text.contains(&format!("startxref\n{table}\n")));
    }
}
