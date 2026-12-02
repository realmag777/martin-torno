//! A small PDF writer for printable lists: a title, a table and page
//! numbers on A4 pages. It uses the Helvetica fonts every PDF reader has, so
//! nothing is embedded and no library is needed. Text is written in the
//! Windows-1252 encoding, which covers Spanish.

use encoding_rs::WINDOWS_1252;

const PAGE_W: f32 = 595.0;
const PAGE_H: f32 = 842.0;
const MARGIN: f32 = 40.0;
const ROW_H: f32 = 15.0;
const FONT_SIZE: f32 = 9.0;

/// One column of the table.
pub struct Column {
    pub title: String,
    /// Width in points; the widths should add up to the printable width.
    pub width: f32,
    pub right: bool,
}

/// A list to print.
pub struct Table {
    pub title: String,
    pub subtitle: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<String>>,
    /// Text of the page number, with `{n}` and `{total}`.
    pub page_text: String,
}

/// Printable width of a page, for laying out the columns.
pub const CONTENT_W: f32 = PAGE_W - MARGIN * 2.0;

/// Width of a character of Helvetica in thousandths of the font size.
/// Accented letters are as wide as their base letter.
fn char_width(c: char) -> u32 {
    const ASCII: [u16; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, // space .. /
        556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, // 0 .. ?
        1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, // @ .. O
        667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, // P .. _
        333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, // ` .. o
        556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584, // p .. ~
    ];
    let base = match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        'Á' | 'À' | 'Ä' | 'Â' | 'Ã' => 'A',
        'É' | 'È' | 'Ë' | 'Ê' => 'E',
        'Í' | 'Ì' | 'Ï' | 'Î' => 'I',
        'Ó' | 'Ò' | 'Ö' | 'Ô' | 'Õ' => 'O',
        'Ú' | 'Ù' | 'Ü' | 'Û' => 'U',
        'Ñ' => 'N',
        'Ç' => 'C',
        '€' => '0',
        '·' | '¡' => '.',
        '¿' => '?',
        '«' | '»' => '0',
        'º' | 'ª' => '`',
        '…' => return 1000,
        other => other,
    };
    match base as u32 {
        code @ 32..=126 => ASCII[(code - 32) as usize] as u32,
        _ => 556,
    }
}

/// Width of a text in points. Bold text is a little wider.
pub fn text_width(text: &str, size: f32, bold: bool) -> f32 {
    let units: u32 = text.chars().map(char_width).sum();
    units as f32 * size / 1000.0 * if bold { 1.06 } else { 1.0 }
}

/// Cut a text so that it fits a width, ending it with "…" when it is cut.
pub fn fit(text: &str, width: f32, size: f32, bold: bool) -> String {
    if text_width(text, size, bold) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        let candidate = format!("{out}{c}…");
        if text_width(&candidate, size, bold) > width {
            break;
        }
        out.push(c);
    }
    format!("{}…", out.trim_end())
}

/// A PDF text string: Windows-1252 bytes with the special characters escaped.
fn pdf_string(text: &str, out: &mut Vec<u8>) {
    let (bytes, _, _) = WINDOWS_1252.encode(text);
    out.push(b'(');
    for &byte in bytes.iter() {
        match byte {
            b'(' | b')' | b'\\' => {
                out.push(b'\\');
                out.push(byte);
            }
            // Characters the encoding does not have arrive as "&#NNN;".
            b'\r' | b'\n' | b'\t' => out.push(b' '),
            _ => out.push(byte),
        }
    }
    out.push(b')');
}

struct Page {
    content: Vec<u8>,
}

impl Page {
    fn new() -> Page {
        Page { content: Vec::new() }
    }

    fn text(&mut self, x: f32, y: f32, size: f32, bold: bool, gray: f32, text: &str) {
        let font = if bold { "F2" } else { "F1" };
        self.content
            .extend_from_slice(format!("BT /{font} {size:.1} Tf {gray:.2} g {x:.2} {y:.2} Td ").as_bytes());
        pdf_string(text, &mut self.content);
        self.content.extend_from_slice(b" Tj ET\n");
    }

    fn line(&mut self, x1: f32, y: f32, x2: f32, gray: f32, width: f32) {
        self.content
            .extend_from_slice(format!("{gray:.2} G {width:.2} w {x1:.2} {y:.2} m {x2:.2} {y:.2} l S\n").as_bytes());
    }
}

/// Rows that fit one page under the heading.
fn rows_per_page() -> usize {
    let top = PAGE_H - MARGIN - 62.0;
    let bottom = MARGIN + 24.0;
    ((top - bottom) / ROW_H) as usize
}

fn draw_page(table: &Table, rows: &[Vec<String>], number: usize, total: usize) -> Page {
    let mut page = Page::new();
    let mut y = PAGE_H - MARGIN - 12.0;
    page.text(MARGIN, y, 15.0, true, 0.1, &fit(&table.title, CONTENT_W, 15.0, true));
    y -= 15.0;
    page.text(MARGIN, y, 9.0, false, 0.45, &fit(&table.subtitle, CONTENT_W, 9.0, false));
    y -= 22.0;

    // Column titles.
    let mut x = MARGIN;
    for column in &table.columns {
        let title = fit(&column.title, column.width - 6.0, 8.0, true);
        let at = if column.right { x + column.width - 3.0 - text_width(&title, 8.0, true) } else { x + 3.0 };
        page.text(at, y, 8.0, true, 0.35, &title);
        x += column.width;
    }
    y -= 5.0;
    page.line(MARGIN, y, PAGE_W - MARGIN, 0.3, 0.8);
    y -= 11.0;

    for row in rows {
        let mut x = MARGIN;
        for (column, cell) in table.columns.iter().zip(row) {
            let text = fit(cell, column.width - 6.0, FONT_SIZE, false);
            let at = if column.right { x + column.width - 3.0 - text_width(&text, FONT_SIZE, false) } else { x + 3.0 };
            page.text(at, y, FONT_SIZE, false, 0.1, &text);
            x += column.width;
        }
        page.line(MARGIN, y - 4.5, PAGE_W - MARGIN, 0.85, 0.4);
        y -= ROW_H;
    }

    let footer = table.page_text.replace("{n}", &number.to_string()).replace("{total}", &total.to_string());
    let at = (PAGE_W - text_width(&footer, 8.0, false)) / 2.0;
    page.text(at, MARGIN - 6.0, 8.0, false, 0.45, &footer);
    page
}

/// Build the PDF file of a table.
pub fn render(table: &Table) -> Vec<u8> {
    let per_page = rows_per_page().max(1);
    let chunks: Vec<&[Vec<String>]> = if table.rows.is_empty() {
        vec![&[]]
    } else {
        table.rows.chunks(per_page).collect()
    };
    let total = chunks.len();
    let pages: Vec<Page> = chunks
        .iter()
        .enumerate()
        .map(|(index, rows)| draw_page(table, rows, index + 1, total))
        .collect();

    // Objects: 1 catalog, 2 page tree, 3 and 4 fonts, then a page and its
    // content stream for every page.
    let mut out: Vec<u8> = Vec::new();
    let mut offsets: Vec<usize> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut object = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    object(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    let kids: Vec<String> = (0..total).map(|i| format!("{} 0 R", 5 + i * 2)).collect();
    object(
        &mut out,
        format!("<< /Type /Pages /Count {total} /Kids [{}] >>", kids.join(" ")).as_bytes(),
    );
    object(&mut out, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>");
    object(&mut out, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>");
    for (index, page) in pages.iter().enumerate() {
        let content_id = 6 + index * 2;
        object(
            &mut out,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_W} {PAGE_H}] \
                 /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {content_id} 0 R >>"
            )
            .as_bytes(),
        );
        let mut stream = format!("<< /Length {} >>\nstream\n", page.content.len()).into_bytes();
        stream.extend_from_slice(&page.content);
        stream.extend_from_slice(b"\nendstream");
        object(&mut out, &stream);
    }
    let xref_at = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n", offsets.len() + 1).as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: usize) -> Table {
        Table {
            title: "Sparta Gym · Bloqueados".into(),
            subtitle: "18/11/2026 · 3 socios".into(),
            columns: vec![
                Column { title: "Código".into(), width: 60.0, right: false },
                Column { title: "Socio".into(), width: 355.0, right: false },
                Column { title: "Deuda".into(), width: 100.0, right: true },
            ],
            rows: (0..rows)
                .map(|i| vec![format!("{}", 1000 + i), "Muñoz Peña (hijo), Íñigo".to_string(), "70,00 €".to_string()])
                .collect(),
            page_text: "Página {n} de {total}".into(),
        }
    }

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    #[test]
    fn the_file_is_a_well_formed_pdf() {
        let pdf = render(&table(3));
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        // Every offset of the cross-reference table points at its object.
        let text = String::from_utf8_lossy(&pdf).into_owned();
        let xref_at: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(pdf[xref_at..].starts_with(b"xref\n"));
        let entries: Vec<usize> = String::from_utf8_lossy(&pdf[xref_at..])
            .lines()
            .filter(|line| line.ends_with(" 00000 n "))
            .map(|line| line[..10].parse().unwrap())
            .collect();
        assert_eq!(entries.len(), 6);
        for (index, offset) in entries.iter().enumerate() {
            assert!(pdf[*offset..].starts_with(format!("{} 0 obj\n", index + 1).as_bytes()), "object {}", index + 1);
        }
        // The stream length matches the stream.
        let stream_at = find(&pdf, b"stream\n").unwrap() + 7;
        let stream_end = find(&pdf, b"\nendstream").unwrap();
        let declared: usize = text.split("/Length ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        assert_eq!(stream_end - stream_at, declared);
    }

    #[test]
    fn spanish_text_is_written_in_windows_1252_and_escaped() {
        let pdf = render(&table(1));
        // "Muñoz Peña \(hijo\), Íñigo" with ñ = F1 and Í = CD.
        assert!(find(&pdf, b"(Mu\xF1oz Pe\xF1a \\(hijo\\), \xCD\xF1igo)").is_some());
        assert!(find(&pdf, b"(70,00 \x80)").is_some(), "the euro sign");
        assert!(find(&pdf, b"(P\xE1gina 1 de 1)").is_some());
    }

    #[test]
    fn long_lists_run_over_several_pages() {
        let per_page = rows_per_page();
        assert!(per_page > 40, "{per_page} rows per page");
        let pdf = render(&table(per_page * 2 + 1));
        let text = String::from_utf8_lossy(&pdf).into_owned();
        assert!(text.contains("/Type /Pages /Count 3 "));
        assert!(find(&pdf, b"(P\xE1gina 3 de 3)").is_some());
        // An empty list still gives one page with the heading.
        let empty = String::from_utf8_lossy(&render(&table(0))).into_owned();
        assert!(empty.contains("/Count 1 "));
    }

    #[test]
    fn text_is_measured_and_cut_to_its_column() {
        assert_eq!(text_width("0000", 10.0, false), 22.24);
        assert!(text_width("Wide", 10.0, true) > text_width("Wide", 10.0, false));
        assert_eq!(fit("Ana", 100.0, 9.0, false), "Ana");
        let cut = fit("Fernández de la Torre y Martínez del Campo, María de los Ángeles", 120.0, 9.0, false);
        assert!(cut.ends_with('…') && cut.len() < 40, "{cut}");
        assert!(text_width(&cut, 9.0, false) <= 120.0);
    }
}
