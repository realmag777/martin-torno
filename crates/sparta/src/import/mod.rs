//! Import of data from the old programs.
//!
//! A file is first read into a plain `Table` (CSV or Excel). An `Importer`
//! then turns the table into a plan: what would be created, updated or
//! skipped. Nothing is written until the plan is applied, so every import is
//! previewed first. The GymGest database importer will be one more
//! implementation of the same trait once its file format is known.

pub mod members;

use std::collections::HashMap;
use std::io::Cursor;

use anyhow::{anyhow, bail};
use calamine::{Data, DataType, Reader};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// A file as rows of text cells; the first row holds the column titles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Line number in the file of every row (the header is usually line 1).
    pub lines: Vec<usize>,
}

impl Table {
    /// Cell of a row by column index; empty when the row is short.
    pub fn cell<'a>(row: &'a [String], column: usize) -> &'a str {
        row.get(column).map(|s| s.as_str()).unwrap_or("")
    }

    /// File line of the row at `index`, for messages shown to the user.
    pub fn line(&self, index: usize) -> usize {
        self.lines.get(index).copied().unwrap_or(index + 2)
    }
}

/// Which column of the file feeds which target field: `field -> column`.
pub type Mapping = HashMap<String, usize>;

#[derive(Debug, Clone, Serialize)]
pub struct FieldInfo {
    pub key: &'static str,
    /// Dictionary key of the label shown in the mapping screen.
    pub label: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Create,
    Update,
    Skip,
}

/// What the import would do with one row of the file.
#[derive(Debug, Clone, Serialize)]
pub struct RowPlan {
    /// Line number in the file (the header is line 1).
    pub line: usize,
    pub action: Action,
    /// Short description of the row for the preview.
    pub title: String,
    /// Changed fields as `field: old -> new` (updates) or the new values.
    pub changes: Vec<String>,
    /// Problems found in the row; dictionary keys with optional detail.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    pub created: usize,
    pub updated: usize,
    pub skipped: usize,
}

impl Summary {
    pub fn of(plans: &[RowPlan]) -> Summary {
        let mut summary = Summary::default();
        for plan in plans {
            match plan.action {
                Action::Create => summary.created += 1,
                Action::Update => summary.updated += 1,
                Action::Skip => summary.skipped += 1,
            }
        }
        summary
    }
}

/// One kind of import. Implementations must not write in `plan`.
pub trait Importer: Sync {
    /// Identifier used by the API ("members").
    fn kind(&self) -> &'static str;
    /// Target fields a column can be mapped to.
    fn fields(&self) -> Vec<FieldInfo>;
    /// Guess the mapping from the column titles.
    fn guess_mapping(&self, headers: &[String]) -> Mapping;
    /// Decide what each row would do, without changing the database.
    fn plan(&self, conn: &Connection, table: &Table, mapping: &Mapping) -> anyhow::Result<Vec<RowPlan>>;
    /// Carry out the plan. The caller provides a transaction.
    fn apply(&self, conn: &Connection, table: &Table, mapping: &Mapping, now: &str, today: &str) -> anyhow::Result<Summary>;
}

static MEMBERS: members::MembersImporter = members::MembersImporter;

pub fn importer(kind: &str) -> Option<&'static dyn Importer> {
    match kind {
        "members" => Some(&MEMBERS),
        _ => None,
    }
}

/// An uploaded file waiting for its mapping, preview and apply steps.
#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub kind: String,
    pub file_name: String,
    pub table: Table,
}

#[derive(Debug, Deserialize)]
pub struct PlanRequest {
    pub session: String,
    pub mapping: Mapping,
}

// ----------------------------------------------------------- text helpers

/// Lower case, no accents, single spaces, only letters and digits.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = true;
    for c in text.chars() {
        let folded = match c {
            'á' | 'à' | 'ä' | 'â' | 'Á' | 'À' | 'Ä' | 'Â' => 'a',
            'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'Ó' | 'Ò' | 'Ö' | 'Ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => 'u',
            'ñ' | 'Ñ' => 'n',
            'ç' | 'Ç' => 'c',
            other => other.to_ascii_lowercase(),
        };
        if folded.is_ascii_alphanumeric() {
            out.push(folded);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim_end().to_string()
}

/// Parse the date formats the old programs export; returns `YYYY-MM-DD`.
pub fn parse_date(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Drop a time part ("12/03/2019 0:00:00").
    let date_part = text.split([' ', 'T']).next().unwrap_or(text);
    let pieces: Vec<&str> = date_part.split(['/', '-', '.']).collect();
    if pieces.len() != 3 || pieces.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let numbers: Vec<i32> = pieces.iter().filter_map(|p| p.parse().ok()).collect();
    if numbers.len() != 3 {
        return None;
    }
    let (year, month, day) = if pieces[0].len() == 4 {
        (numbers[0], numbers[1], numbers[2])
    } else {
        let year = if pieces[2].len() <= 2 {
            // Two-digit years: 00-30 are 2000s, the rest 1900s.
            if numbers[2] <= 30 { 2000 + numbers[2] } else { 1900 + numbers[2] }
        } else {
            numbers[2]
        };
        (year, numbers[1], numbers[0])
    };
    chrono::NaiveDate::from_ymd_opt(year, month as u32, day as u32)
        .filter(|d| (1900..=2100).contains(&chrono::Datelike::year(d)))
        .map(|d| d.format("%Y-%m-%d").to_string())
}

pub fn parse_bool(text: &str) -> bool {
    matches!(
        normalize(text).as_str(),
        "s" | "si" | "x" | "1" | "true" | "verdadero" | "v" | "yes" | "y"
    ) || text.trim() == "-1"
}

// ----------------------------------------------------------- file reading

/// Decode text exported by old Windows programs: UTF-8 when it is valid
/// (with or without BOM), otherwise Windows-1252.
pub fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Some(stripped) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (text, _, _) = encoding_rs::UTF_16LE.decode(stripped);
        return text.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    }
}

/// Pick the delimiter that splits the first lines most consistently.
fn sniff_delimiter(text: &str) -> u8 {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).take(10).collect();
    let mut best = (b';', 0usize);
    for candidate in [b';', b',', b'\t', b'|'] {
        let counts: Vec<usize> = lines
            .iter()
            .map(|line| line.bytes().filter(|b| *b == candidate).count())
            .collect();
        let first = counts.first().copied().unwrap_or(0);
        if first == 0 {
            continue;
        }
        // Lines that agree with the header line on the number of delimiters.
        let agreeing = counts.iter().filter(|c| **c == first).count();
        let score = agreeing * 1000 + first;
        if score > best.1 {
            best = (candidate, score);
        }
    }
    best.0
}

/// Build a table from `(file line, cells)` pairs: the first non-empty row is
/// the header, completely empty rows are dropped.
fn finish_table(mut numbered: Vec<(usize, Vec<String>)>) -> anyhow::Result<Table> {
    numbered.retain(|(_, row)| row.iter().any(|cell| !cell.trim().is_empty()));
    if numbered.is_empty() {
        bail!("the file has no rows");
    }
    let (_, header_row) = numbered.remove(0);
    let headers: Vec<String> = header_row.into_iter().map(|h| h.trim().to_string()).collect();
    let mut rows = Vec::with_capacity(numbered.len());
    let mut lines = Vec::with_capacity(numbered.len());
    for (line, row) in numbered {
        rows.push(row.into_iter().map(|cell| cell.trim().to_string()).collect());
        lines.push(line);
    }
    Ok(Table { headers, rows, lines })
}

/// Split CSV text into rows of cells, each with the file line it starts on.
///
/// Rules: cells are separated by `delimiter`; a cell that starts with a
/// double quote runs to the closing quote and may contain delimiters, line
/// breaks and doubled quotes; a quote inside an unquoted cell is ordinary
/// text.
fn parse_csv(text: &str, delimiter: char) -> Vec<(usize, Vec<String>)> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_quotes = false;
    let mut line = 1usize;
    let mut row_line = 1usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cell.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                if c == '\n' {
                    line += 1;
                }
                cell.push(c);
            }
        } else if c == '"' && cell.is_empty() {
            in_quotes = true;
        } else if c == delimiter {
            row.push(std::mem::take(&mut cell));
        } else if c == '\n' {
            row.push(std::mem::take(&mut cell));
            rows.push((row_line, std::mem::take(&mut row)));
            line += 1;
            row_line = line;
        } else if c != '\r' {
            cell.push(c);
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push((row_line, row));
    }
    rows
}

pub fn read_csv(bytes: &[u8]) -> anyhow::Result<Table> {
    let text = decode_text(bytes);
    let delimiter = sniff_delimiter(&text) as char;
    finish_table(parse_csv(&text, delimiter))
}

fn excel_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(text) => text.clone(),
        // Whole numbers come out of Excel as floats; print them without ".0".
        Data::Float(value) if value.fract() == 0.0 && value.abs() < 1e15 => format!("{}", *value as i64),
        Data::DateTime(_) | Data::DateTimeIso(_) => match cell.as_date() {
            Some(date) => date.format("%Y-%m-%d").to_string(),
            None => cell.to_string(),
        },
        other => other.to_string(),
    }
}

pub fn read_excel(bytes: &[u8]) -> anyhow::Result<Table> {
    let mut workbook = calamine::open_workbook_auto_from_rs(Cursor::new(bytes.to_vec()))
        .map_err(|e| anyhow!("cannot open the spreadsheet: {e}"))?;
    let range = workbook
        .worksheet_range_at(0)
        .ok_or_else(|| anyhow!("the spreadsheet has no sheets"))?
        .map_err(|e| anyhow!("cannot read the first sheet: {e}"))?;
    // Rows of the sheet are numbered from the first used row.
    let first_row = range.start().map(|(row, _)| row as usize).unwrap_or(0);
    let rows: Vec<(usize, Vec<String>)> = range
        .rows()
        .enumerate()
        .map(|(index, row)| (first_row + index + 1, row.iter().map(excel_cell).collect()))
        .collect();
    finish_table(rows)
}

/// Read an uploaded file by its content and name.
pub fn read_table(bytes: &[u8], file_name: &str) -> anyhow::Result<Table> {
    let lower = file_name.to_ascii_lowercase();
    let looks_like_excel = bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]);
    if looks_like_excel || lower.ends_with(".xls") || lower.ends_with(".xlsx") || lower.ends_with(".ods") {
        read_excel(bytes)
    } else {
        read_csv(bytes)
    }
}

/// Find the column whose title matches one of the synonyms (already
/// normalized). Exact matches win over "starts with".
pub fn find_column(headers: &[String], synonyms: &[&str], taken: &[usize]) -> Option<usize> {
    let normalized: Vec<String> = headers.iter().map(|h| normalize(h)).collect();
    for synonym in synonyms {
        if let Some(index) = normalized.iter().position(|h| h == synonym) {
            if !taken.contains(&index) {
                return Some(index);
            }
        }
    }
    for synonym in synonyms {
        if let Some(index) = normalized
            .iter()
            .position(|h| h.starts_with(&format!("{synonym} ")))
        {
            if !taken.contains(&index) {
                return Some(index);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_folds_case_accents_and_punctuation() {
        assert_eq!(normalize("  Nº Tarjeta "), "n tarjeta");
        assert_eq!(normalize("F. de Alta"), "f de alta");
        assert_eq!(normalize("Población"), "poblacion");
        assert_eq!(normalize("MUÑOZ-GARCÍA"), "munoz garcia");
        assert_eq!(normalize("E-Mail"), "e mail");
    }

    #[test]
    fn dates_in_the_usual_export_formats() {
        assert_eq!(parse_date("05/03/2019").as_deref(), Some("2019-03-05"));
        assert_eq!(parse_date("5-3-2019").as_deref(), Some("2019-03-05"));
        assert_eq!(parse_date("05.03.19").as_deref(), Some("2019-03-05"));
        assert_eq!(parse_date("05/03/85").as_deref(), Some("1985-03-05"));
        assert_eq!(parse_date("2019-03-05").as_deref(), Some("2019-03-05"));
        assert_eq!(parse_date("05/03/2019 0:00:00").as_deref(), Some("2019-03-05"));
        assert_eq!(parse_date("31/02/2019"), None);
        assert_eq!(parse_date("marzo"), None);
        assert_eq!(parse_date(""), None);
    }

    #[test]
    fn booleans() {
        for yes in ["S", "Sí", "si", "X", "1", "-1", "True", "VERDADERO"] {
            assert!(parse_bool(yes), "{yes}");
        }
        for no in ["", "N", "No", "0", "False", "falso"] {
            assert!(!parse_bool(no), "{no}");
        }
    }

    #[test]
    fn csv_with_semicolons_and_windows_1252() {
        // "Población" and "Muñoz" encoded as Windows-1252.
        let bytes = b"Nombre;Apellidos;Poblaci\xF3n\r\nAna;1107 Mu\xF1oz Girbes;Ibi\r\n\r\nLuis;\"Roma; hijo\";Onil\r\n";
        let table = read_csv(bytes).unwrap();
        assert_eq!(table.headers, vec!["Nombre", "Apellidos", "Población"]);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0][1], "1107 Muñoz Girbes");
        assert_eq!(table.rows[1][1], "Roma; hijo");
        // The blank line in the middle does not shift the line numbers.
        assert_eq!(table.lines, vec![2, 4]);
        assert_eq!(table.line(1), 4);
    }

    #[test]
    fn csv_quoting_rules() {
        let rows = parse_csv("a;\"x \"\"y\"\"; z\";c\n\"two\nlines\";5\" tubo;\n\nlast", ';');
        assert_eq!(rows[0], (1, vec!["a".to_string(), "x \"y\"; z".to_string(), "c".to_string()]));
        // A quoted cell may hold a line break; the row still starts on line 2.
        assert_eq!(rows[1], (2, vec!["two\nlines".to_string(), "5\" tubo".to_string(), String::new()]));
        // The blank line 4 is an empty row; the last row has no line break.
        assert_eq!(rows[2], (4, vec![String::new()]));
        assert_eq!(rows[3], (5, vec!["last".to_string()]));
    }

    #[test]
    fn csv_with_commas_tabs_and_utf8_bom() {
        let table = read_csv("\u{feff}No,Name,Card No\n12,ROMA ANA,3101480\n".as_bytes()).unwrap();
        assert_eq!(table.headers, vec!["No", "Name", "Card No"]);
        assert_eq!(table.rows[0], vec!["12", "ROMA ANA", "3101480"]);
        let table = read_csv(b"No\tName\n12\tROMA, ANA\n").unwrap();
        assert_eq!(table.rows[0], vec!["12", "ROMA, ANA"]);
    }

    #[test]
    fn short_rows_and_empty_files() {
        let table = read_csv(b"a;b;c\n1;2\n").unwrap();
        assert_eq!(Table::cell(&table.rows[0], 1), "2");
        assert_eq!(Table::cell(&table.rows[0], 2), "");
        assert!(read_csv(b"").is_err());
        assert!(read_csv(b"\n\n").is_err());
    }

    #[test]
    fn column_guessing_prefers_exact_titles() {
        let headers: Vec<String> = ["Código", "Nº Tarjeta", "Nombre", "Nombre completo", "Tlf"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(find_column(&headers, &["nombre"], &[]), Some(2));
        assert_eq!(find_column(&headers, &["n tarjeta", "tarjeta"], &[]), Some(1));
        assert_eq!(find_column(&headers, &["telefono", "tlf"], &[]), Some(4));
        assert_eq!(find_column(&headers, &["email"], &[]), None);
        // A column already used by another field is not offered again.
        assert_eq!(find_column(&headers, &["nombre"], &[2]), Some(3));
    }
}
