//! Bảng: CSV, bảng tính và danh sách file trong gói nén.
use crate::{Body, Doc};
use anyhow::{Context as _, Result, anyhow};
use calamine::{Data, Reader as _};
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Trên mức này chỉ hiện phần đầu, để bảng lớn không chiếm hết RAM.
const CELLS: usize = 2_000_000;
const COLUMNS: usize = 1024;

#[derive(Debug, Default)]
pub struct Table {
    pub name: String,
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    /// Dòng đầu là tiêu đề; bảng tính thì dùng tên cột A, B, C….
    fn new(name: String, mut rows: Vec<Vec<String>>, letters: bool) -> Self {
        let n = rows.iter().map(Vec::len).max().unwrap_or(0);
        let head = if letters { (0..n).map(letter).collect() } else if rows.is_empty() { vec![] } else {
            let mut h = rows.remove(0);
            h.extend((h.len()..n).map(letter));
            h
        };
        Self { name, head, rows }
    }
}

fn letter(mut i: usize) -> String {
    let mut out = vec![];
    loop {
        out.push(b'A' + (i % 26) as u8);
        if i < 26 { break }
        i = i / 26 - 1;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

/// Dấu ngăn cột: dấu xuất hiện đều nhất trong vài dòng đầu.
fn separator(text: &str) -> char {
    let lines: Vec<_> = text.lines().filter(|l| !l.trim().is_empty()).take(10).collect();
    let count = |c: char| lines.iter().map(|l| { let mut q = false; l.chars().filter(|x| { if *x == '"' { q = !q } *x == c && !q }).count() }).collect::<Vec<_>>();
    [',', ';', '\t', '|'].into_iter().map(|c| { let n = count(c); let min = n.iter().min().copied().unwrap_or(0); (min, n.iter().filter(|x| **x == min).count(), c) }).rev().max_by_key(|x| (x.0 > 0, x.1, x.0)).filter(|x| x.0 > 0).map_or(',', |x| x.2)
}

pub fn csv(text: &str) -> Doc {
    let by = separator(text);
    let (mut rows, mut row, mut cell, mut quoted, mut cells) = (vec![], vec![], String::new(), false, 0);
    let mut it = text.chars().peekable();
    let mut cut = false;
    while let Some(c) = it.next() {
        match c {
            '"' if quoted => if it.next_if_eq(&'"').is_some() { cell.push('"') } else { quoted = false },
            '"' if cell.is_empty() => quoted = true,
            c if quoted => cell.push(c),
            c if c == by => row.push(std::mem::take(&mut cell)),
            '\r' if it.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut cell));
                cells += row.len();
                let r = std::mem::take(&mut row);
                if r.len() > 1 || !r[0].is_empty() { rows.push(r) }
                if cells > CELLS { cut = true; break }
            }
            c => cell.push(c),
        }
    }
    if !cut && (!cell.is_empty() || !row.is_empty()) {
        row.push(cell);
        rows.push(row);
    }
    for r in &mut rows { r.truncate(COLUMNS) }
    let n = rows.len();
    let mut doc = Doc::from(Body::Tables(vec![Table::new(String::new(), rows, false)]));
    if cut { doc.notes.push(format!("Bảng lớn: chỉ hiện {n} dòng đầu.")) }
    doc
}

pub fn workbook(bytes: Vec<u8>) -> Result<Doc> {
    catch_unwind(AssertUnwindSafe(|| {
        let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|e| anyhow!("Không đọc được bảng tính: {e}"))?;
        let (mut out, mut left, mut notes) = (vec![], CELLS, vec![]);
        for name in book.sheet_names() {
            let Ok(r) = book.worksheet_range(&name) else { continue };
            let (top, side) = r.start().map_or((0, 0), |s| (s.0 as usize, s.1 as usize));
            let mut rows: Vec<Vec<String>> = vec![];
            // Giữ đúng vị trí ô khi bảng không bắt đầu từ A1.
            rows.extend((0..top.min(1000)).map(|_| vec![]));
            for row in r.rows() {
                if left == 0 { notes.push(format!("Bảng lớn: chỉ hiện {} dòng đầu.", rows.len())); break }
                left = left.saturating_sub(row.len());
                rows.push((0..side.min(COLUMNS)).map(|_| String::new()).chain(row.iter().map(show)).take(COLUMNS).collect());
            }
            out.push(Table::new(name, rows, true));
        }
        Ok(Doc { body: Body::Tables(out), notes, ..Doc::default() })
    })).unwrap_or_else(|_| Err(anyhow!("Bảng tính bị hỏng")))
}

fn show(d: &Data) -> String {
    match d {
        Data::DateTime(t) if t.is_datetime() => {
            let (y, m, d, h, mi, s, _) = t.to_ymd_hms_milli();
            if (h, mi, s) == (0, 0, 0) { format!("{y:04}-{m:02}-{d:02}") } else { format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}") }
        }
        d => d.to_string(),
    }
}

pub fn archive(bytes: Vec<u8>) -> Result<Doc> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).context("Gói nén bị hỏng")?;
    let mut rows = vec![];
    for i in 0..z.len().min(200_000) {
        let f = z.by_index_raw(i)?;
        let when = f.last_modified().map(|t| format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year(), t.month(), t.day(), t.hour(), t.minute())).unwrap_or_default();
        rows.push(vec![f.name().map(|n| n.into_owned()).unwrap_or_default(), f.size().to_string(), f.compressed_size().to_string(), when]);
    }
    rows.sort();
    let head = ["Tên", "Kích thước", "Đã nén", "Ngày sửa"].map(String::from).to_vec();
    Ok(Body::Tables(vec![Table { name: String::new(), head, rows }]).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(d: Doc) -> Table {
        match d.body { Body::Tables(mut t) => t.remove(0), _ => panic!() }
    }

    #[test]
    fn reads_csv_of_any_flavour() {
        let t = one(csv("tên,ghi chú\r\n\"A, B\",\"nói \"\"chào\"\"\ndòng 2\"\r\n\r\nc,d,e"));
        assert_eq!(t.head, ["tên", "ghi chú", "C"]);
        assert_eq!(t.rows, [vec!["A, B", "nói \"chào\"\ndòng 2"], vec!["c", "d", "e"]]);
        assert_eq!(one(csv("a;b\n1,5;2")).rows[0], ["1,5", "2"]);
        assert_eq!(one(csv("a\tb\n1\t")).rows[0], ["1", ""]);
        assert!(one(csv("")).head.is_empty());
        assert_eq!([letter(0), letter(25), letter(26), letter(701), letter(702)], ["A", "Z", "AA", "ZZ", "AAA"]);
    }

    #[test]
    fn refuses_broken_files() {
        assert!(workbook(b"PK\x03\x04xx".to_vec()).is_err() && archive(vec![1, 2, 3]).is_err());
    }
}
