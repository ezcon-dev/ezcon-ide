//! Đọc tài liệu: đưa mỗi định dạng về Markdown, HTML, bảng, ảnh hoặc trang PDF để IDE vẽ.
//! Crate này không vẽ gì và không gọi mạng.
use anyhow::{Context as _, Result, bail};
use std::collections::HashMap;
use std::path::Path;

pub mod figure;
mod latex;
mod markup;
mod md;
mod notebook;
mod office;
pub mod pdf;
mod rtf;
pub mod sheet;

pub use office::unescape;

/// Trên mức này không đọc, để một file không làm tràn RAM.
const MAX: u64 = 128 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Markdown, Html, Latex, Rst, Asciidoc, Org, Notebook, Csv, Svg, Mermaid,
    Pdf, Word, Slides, OpenDocument, Sheet, Book, Rtf, Archive,
}

impl Kind {
    pub fn of(path: &Path) -> Option<Self> {
        Some(match path.extension()?.to_str()?.to_lowercase().as_str() {
            "md" | "markdown" | "mdown" | "mkd" | "mdx" | "mdc" | "qmd" | "rmd" => Self::Markdown,
            "html" | "htm" | "xhtml" => Self::Html,
            "tex" | "latex" | "ltx" => Self::Latex,
            "rst" => Self::Rst,
            "adoc" | "asciidoc" => Self::Asciidoc,
            "org" => Self::Org,
            "ipynb" => Self::Notebook,
            "csv" | "tsv" | "tab" | "psv" => Self::Csv,
            "svg" => Self::Svg,
            "mmd" | "mermaid" => Self::Mermaid,
            "pdf" => Self::Pdf,
            "docx" | "docm" | "dotx" | "dotm" => Self::Word,
            "pptx" | "pptm" | "ppsx" | "potx" => Self::Slides,
            "odt" | "ott" | "odp" | "otp" => Self::OpenDocument,
            "xlsx" | "xlsm" | "xlsb" | "xls" | "xla" | "xlam" | "ods" => Self::Sheet,
            "epub" => Self::Book,
            "rtf" => Self::Rtf,
            "zip" | "jar" | "war" | "aar" | "apk" | "ipa" | "whl" | "vsix" | "nupkg" | "xpi" | "esuext" => Self::Archive,
            _ => return None,
        })
    }

    /// Là file chữ, nên sửa được mã nguồn và chuyển qua lại giữa hai cách xem.
    pub fn source(self) -> bool {
        !matches!(self, Self::Pdf | Self::Word | Self::Slides | Self::OpenDocument | Self::Sheet | Self::Book | Self::Rtf | Self::Archive)
    }

    /// Mở ra là đọc ngay. HTML trong dự án thường là mã đang viết, nên vẫn mở mã nguồn.
    pub fn reads_first(self) -> bool {
        self != Self::Html
    }
}

#[derive(Debug)]
pub enum Body {
    Markdown(String),
    Html(String),
    Tables(Vec<sheet::Table>),
    Svg(String),
}

impl Default for Body {
    fn default() -> Self {
        Self::Markdown(String::new())
    }
}

#[derive(Default, Debug)]
pub struct Doc {
    pub body: Body,
    /// Ảnh nằm trong tài liệu, theo địa chỉ dùng trong `body`.
    pub images: HashMap<String, Vec<u8>>,
    /// Điều người đọc cần biết, vd. phần chưa hiện được.
    pub notes: Vec<String>,
}

impl From<Body> for Doc {
    fn from(body: Body) -> Self {
        Self { body, ..Self::default() }
    }
}

/// Đọc file chữ đang mở trong editor. `path` để tìm file kèm theo, như ảnh và `\input`.
pub fn text(kind: Kind, text: &str, path: &Path) -> Result<Doc> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    Ok(match kind {
        Kind::Markdown => Body::Markdown(md::alerts(text)).into(),
        Kind::Html => Body::Html(text.into()).into(),
        Kind::Latex => latex::read(text, dir),
        Kind::Rst => Body::Markdown(markup::rst(text)).into(),
        Kind::Asciidoc => Body::Markdown(markup::asciidoc(text)).into(),
        Kind::Org => Body::Markdown(markup::org(text)).into(),
        Kind::Notebook => notebook::read(text)?,
        Kind::Csv => sheet::csv(text),
        Kind::Svg => Body::Svg(text.into()).into(),
        Kind::Mermaid => Body::Markdown(md::fence("mermaid", text)).into(),
        _ => bail!("Không phải file chữ"),
    })
}

/// Đọc file nhị phân, trừ PDF (xem `pdf`).
pub fn file(kind: Kind, path: &Path) -> Result<Doc> {
    let bytes = load(path)?;
    match kind {
        Kind::Word => office::word(bytes),
        Kind::Slides => office::slides(bytes),
        Kind::OpenDocument => office::open_document(bytes),
        Kind::Book => office::book(bytes),
        Kind::Sheet => sheet::workbook(bytes),
        Kind::Archive => sheet::archive(bytes),
        Kind::Rtf => Ok(Body::Markdown(rtf::read(&bytes)?).into()),
        _ => bail!("Định dạng này chưa đọc được"),
    }
}

pub fn load(path: &Path) -> Result<Vec<u8>> {
    let len = path.metadata().with_context(|| format!("Không mở được {}", path.display()))?.len();
    if len > MAX {
        bail!("File {} MB, vượt giới hạn {} MB", len >> 20, MAX >> 20);
    }
    Ok(std::fs::read(path)?)
}

/// Nội dung của địa chỉ `data:…;base64,…`.
pub fn data_url(url: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let (head, data) = url.strip_prefix("data:")?.split_once(',')?;
    if !head.ends_with(";base64") { return Some(unescape(data).into_bytes()) }
    base64::engine::general_purpose::STANDARD.decode(data.split_whitespace().collect::<String>()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_reader() {
        let k = |p: &str| Kind::of(Path::new(p));
        assert_eq!([k("a/README.MD"), k("b.tex"), k("c.PDF"), k("d.rs"), k("Makefile")], [Some(Kind::Markdown), Some(Kind::Latex), Some(Kind::Pdf), None, None]);
        assert_eq!([data_url("data:image/png;base64,aGk="), data_url("data:image/svg+xml,%3Csvg"), data_url("x")], [Some(b"hi".to_vec()), Some(b"<svg".to_vec()), None]);
        assert!(Kind::Csv.source() && !Kind::Word.source() && !Kind::Html.reads_first());
    }
}
