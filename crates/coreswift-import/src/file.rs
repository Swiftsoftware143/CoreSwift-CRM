//! Turns whatever the old CRM exported (CSV, TSV, XLSX, or a ZIP holding one) into rows of text.
use calamine::{Data, Reader};
use std::io::{Cursor, Read};

pub const MAX_BYTES: usize = 25 * 1024 * 1024;
const MAX_UNZIPPED: u64 = 200 * 1024 * 1024;
const MAX_ROWS: usize = 200_000;
const MAX_COLS: usize = 1_000;

pub struct Table { pub headers: Vec<String>, pub rows: Vec<Row> }
pub struct Row { pub no: i32, pub cells: Vec<String> }

pub fn read(name: &str, bytes: &[u8]) -> Result<Table, String> {
    let raw = if bytes.starts_with(b"PK\x03\x04") { from_zip(bytes)? }
        else if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) || name.to_lowercase().ends_with(".pdf") || bytes.starts_with(b"%PDF") {
            return Err("That file type isn't supported. Export again as CSV or XLSX.".into())
        } else { from_text(bytes)? };
    clean(raw)
}

fn from_zip(bytes: &[u8]) -> Result<Vec<(i32, Vec<String>)>, String> {
    let bad = |_| "That file looks damaged. Export it again and re-upload.".to_string();
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(bad)?;
    let mut size = 0u64;
    let mut names = vec![];
    for i in 0..z.len() {
        let f = z.by_index(i).map_err(bad)?;
        size = size.saturating_add(f.size());
        names.push(f.name().to_string());
    }
    if size > MAX_UNZIPPED { return Err("That file is too big once unzipped. Split it into smaller exports.".into()) }
    if names.iter().any(|n| n == "[Content_Types].xml") { return from_xlsx(bytes) }
    let files: Vec<_> = names.iter().filter(|n| {
        let l = n.to_lowercase();
        !l.starts_with("__macosx") && (l.ends_with(".csv") || l.ends_with(".tsv") || l.ends_with(".txt") || l.ends_with(".xlsx"))
    }).cloned().collect();
    match files.as_slice() {
        [] => Err("There's no CSV or XLSX inside that ZIP.".into()),
        [one] => {
            let mut buf = vec![];
            z.by_name(one).map_err(bad)?.take(MAX_UNZIPPED).read_to_end(&mut buf).map_err(|_| "That ZIP couldn't be read.".to_string())?;
            if one.to_lowercase().ends_with(".xlsx") { from_xlsx(&buf) } else { from_text(&buf) }
        }
        many => Err(format!("That ZIP holds {} files. Unzip it and upload them one at a time: {}", many.len(), many.join(", "))),
    }
}

fn from_xlsx(bytes: &[u8]) -> Result<Vec<(i32, Vec<String>)>, String> {
    let bad = || "That spreadsheet couldn't be read. Try exporting as CSV.".to_string();
    let mut wb: calamine::Xlsx<_> = calamine::Xlsx::new(Cursor::new(bytes)).map_err(|_| bad())?;
    let range = wb.worksheet_range_at(0).ok_or_else(bad)?.map_err(|_| bad())?;
    let first = range.start().map(|s| s.0).unwrap_or(0) as i32;
    Ok(range.rows().enumerate().map(|(i, r)| (first + i as i32 + 1, r.iter().map(cell).collect())).collect())
}

fn cell(d: &Data) -> String {
    match d {
        Data::Empty | Data::Error(_) => String::new(),
        Data::DateTime(x) => x.as_datetime().map(|t| if t.time() == chrono::NaiveTime::MIN { t.format("%Y-%m-%d").to_string() } else { t.format("%Y-%m-%d %H:%M:%S").to_string() }).unwrap_or_default(),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        other => other.to_string(),
    }
}

fn from_text(bytes: &[u8]) -> Result<Vec<(i32, Vec<String>)>, String> {
    let text = match encoding_rs::Encoding::for_bom(bytes) {
        Some((enc, n)) => enc.decode(&bytes[n..]).0,
        None => match std::str::from_utf8(bytes) { Ok(s) => s.into(), Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0 },
    };
    let (mut quoted, mut counts) = (false, [0usize; 3]);
    for ch in text.chars() {
        match ch {
            '"' => quoted = !quoted,
            '\n' if !quoted && counts.iter().any(|c| *c > 0) => break,
            ',' if !quoted => counts[0] += 1,
            ';' if !quoted => counts[1] += 1,
            '\t' if !quoted => counts[2] += 1,
            _ => {}
        }
    }
    let best = (0..3).rev().max_by_key(|i| counts[*i]).unwrap_or(0);
    let mut rd = csv::ReaderBuilder::new().has_headers(false).flexible(true).delimiter([b',', b';', b'\t'][best]).from_reader(text.as_bytes());
    let mut out = vec![];
    for r in rd.records() {
        let r = r.map_err(|_| "That CSV couldn't be read. Export it again and re-upload.".to_string())?;
        let line = r.position().map(|p| p.line() as i32).unwrap_or(0);
        out.push((line, r.iter().map(String::from).collect()));
        if out.len() > MAX_ROWS + 1 { break }
    }
    Ok(out)
}

fn clean(raw: Vec<(i32, Vec<String>)>) -> Result<Table, String> {
    let mut it = raw.into_iter()
        .map(|(n, r)| Row { no: n, cells: r.into_iter().map(|c| c.replace('\0', "").trim().to_string()).collect() })
        .filter(|r| r.cells.iter().any(|c| !c.is_empty()));
    let head = it.next().ok_or("That file is empty.")?;
    let mut rows: Vec<_> = it.collect();
    if rows.is_empty() { return Err("That file has a header but no contacts in it.".into()) }
    if rows.len() > MAX_ROWS { return Err(format!("That file has more than {MAX_ROWS} rows. Split it and import in parts.")) }
    let width = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0).max(head.cells.len());
    if width > MAX_COLS { return Err(format!("That file has more than {MAX_COLS} columns.")) }
    if head.cells.iter().any(|h| h.contains('@') && h.contains('.')) {
        return Err("The first row looks like a contact, not column names. Add a header row (Name, Email, Phone...) and re-upload.".into())
    }
    let headers = (0..width).map(|i| head.cells.get(i).filter(|h| !h.is_empty()).cloned().unwrap_or_else(|| format!("Column {}", i + 1))).collect();
    for r in &mut rows { r.cells.resize(width, String::new()) }
    Ok(Table { headers, rows })
}
