//! The PDF: one file that is PDF/UA-1 and PDF/A-3b, typeset by Typst.
//!
//! The world serves exactly three files — the harness, the template and the print view as
//! JSON — plus the fonts bundled with Typst. Packages, the network
//! and the file system do not exist for it. Values reach the template as JSON data and
//! are never spliced into Typst source.
//!
//! The same document renders to the same bytes: the PDF id is derived from the document
//! itself and the timestamp is its date.

use std::sync::LazyLock;

use typst::diag::{FileError, FileResult, SourceDiagnostic};
use typst::foundations::{Bytes, Datetime, Duration, Smart};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_layout::PagedDocument;
use typst_pdf::{PdfOptions, PdfStandard, PdfStandards, Timestamp};

use crate::{RenderError, view};
use telco_core::document::Letter;

const TEMPLATE: &str = include_str!("../templates/letter.typ");
const LETTER: &str = "#import \"/template.typ\": letter\n#letter(json(\"/view.json\"))\n";

struct Fonts {
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
}

static FONTS: LazyLock<Fonts> = LazyLock::new(|| {
    let mut fonts = Vec::new();
    for data in typst_assets::fonts() {
        fonts.extend(Font::iter(Bytes::new(data)));
    }
    Fonts {
        book: LazyHash::new(FontBook::from_fonts(&fonts)),
        fonts,
    }
});

static LIBRARY: LazyLock<LazyHash<Library>> = LazyLock::new(|| LazyHash::new(Library::default()));

fn id(path: &str) -> FileId {
    let vpath = VirtualPath::new(path).expect("a path this module wrote");
    FileId::new(RootedPath::new(VirtualRoot::Project, vpath))
}

enum Entry {
    Source(Source),
    Data(Bytes),
}

struct Sandbox {
    main: FileId,
    files: Vec<(FileId, Entry)>,
    today: Datetime,
}

impl Sandbox {
    fn new(harness: &str, view: String, today: Datetime) -> Self {
        let main = id("/main.typ");
        let template = id("/template.typ");
        let files = vec![
            (main, Entry::Source(Source::new(main, harness.to_owned()))),
            (
                template,
                Entry::Source(Source::new(template, TEMPLATE.to_owned())),
            ),
            (id("/view.json"), Entry::Data(Bytes::from_string(view))),
        ];
        Self { main, files, today }
    }

    fn get(&self, file: FileId) -> Option<&Entry> {
        self.files
            .iter()
            .find(|(id, _)| *id == file)
            .map(|(_, e)| e)
    }
}

impl World for Sandbox {
    fn library(&self) -> &LazyHash<Library> {
        &LIBRARY
    }
    fn book(&self) -> &LazyHash<FontBook> {
        &FONTS.book
    }
    fn main(&self) -> FileId {
        self.main
    }
    fn source(&self, file: FileId) -> FileResult<Source> {
        match self.get(file) {
            Some(Entry::Source(s)) => Ok(s.clone()),
            Some(Entry::Data(_)) => Err(FileError::NotSource),
            None => Err(missing(file)),
        }
    }
    fn file(&self, file: FileId) -> FileResult<Bytes> {
        match self.get(file) {
            Some(Entry::Source(s)) => Ok(Bytes::from_string(s.text().to_owned())),
            Some(Entry::Data(b)) => Ok(b.clone()),
            None => Err(missing(file)),
        }
    }
    fn font(&self, index: usize) -> Option<Font> {
        FONTS.fonts.get(index).cloned()
    }
    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        Some(self.today)
    }
}

fn missing(file: FileId) -> FileError {
    if let VirtualRoot::Package(_) = file.root() {
        return FileError::Other(Some(
            "packages are not available: a letter must still render without a registry".into(),
        ));
    }
    FileError::NotFound(file.vpath().get_with_slash().into())
}

fn datetime(date: time::Date) -> Result<Datetime, RenderError> {
    Datetime::from_ymd(date.year(), u8::from(date.month()), date.day())
        .ok_or_else(|| RenderError::new(format!("{date} cannot be typeset")))
}

fn messages(diags: &[SourceDiagnostic]) -> String {
    diags
        .iter()
        .map(|d| d.message.to_string())
        .collect::<Vec<_>>()
        .join("; ")
}

fn compile(
    harness: &str,
    view: String,
    date: time::Date,
) -> Result<(PagedDocument, Datetime), RenderError> {
    let today = datetime(date)?;
    let world = Sandbox::new(harness, view, today);
    let document = typst::compile::<PagedDocument>(&world)
        .output
        .map_err(|e| RenderError::new(format!("typesetting failed: {}", messages(&e))))?;
    Ok((document, today))
}

fn typeset(
    harness: &str,
    view: String,
    ident: &str,
    date: time::Date,
) -> Result<Vec<u8>, RenderError> {
    let (document, today) = compile(harness, view, date)?;
    let standards = PdfStandards::new(&[PdfStandard::Ua_1, PdfStandard::A_3b])
        .map_err(|e| RenderError::new(e.message().to_string()))?;
    let options = PdfOptions {
        ident: Smart::Custom(ident.to_owned()),
        creator: Smart::Custom(Some("telco".to_owned())),
        timestamp: Some(Timestamp::new_utc(today)),
        page_ranges: None,
        standards,
        tagged: true,
        pretty: false,
    };
    typst_pdf::pdf(&document, &options)
        .map_err(|e| RenderError::new(format!("PDF export failed: {}", messages(&e))))
}

/// A letter as a PDF that conforms to PDF/UA-1 and PDF/A-3b.
pub fn letter(l: &Letter) -> Result<Vec<u8>, RenderError> {
    let v = view::letter(l);
    let json = serde_json::to_string(&v).map_err(|e| RenderError::new(e.to_string()))?;
    typeset(LETTER, json, &format!("{}-{}", l.kind, l.date), l.date)
}

/// The text the letter's pages show, glyph runs joined by spaces and pages by form feeds:
/// what a reader of the PDF sees, for tests that compare it with the HTML.
pub fn letter_text(l: &Letter) -> Result<String, RenderError> {
    let json =
        serde_json::to_string(&view::letter(l)).map_err(|e| RenderError::new(e.to_string()))?;
    let (document, _) = compile(LETTER, json, l.date)?;
    let mut out = String::new();
    for page in document.pages() {
        collect(&page.frame, &mut out);
        out.push('\u{c}');
    }
    Ok(out)
}

fn collect(frame: &typst::layout::Frame, out: &mut String) {
    use typst::layout::FrameItem;
    for (_, item) in frame.items() {
        match item {
            FrameItem::Group(g) => collect(&g.frame, out),
            FrameItem::Text(t) => {
                out.push_str(t.text.as_str());
                out.push(' ');
            }
            _ => {}
        }
    }
}

/// One outbound call as it may appear on the customer's itemisation.
#[derive(serde::Serialize)]
pub struct ItemisedCall {
    pub answered_at: String,
    pub destination: String,
    pub seconds: i64,
    pub billed_units: u64,
    pub amount: String,
    /// Zero-based positions in the sealed month.
    pub lines: Vec<usize>,
}

/// Render the same permitted calls as the online statement, without an embedded data file.
pub fn itemisation(
    number: &str,
    date: time::Date,
    prices: &str,
    calls: &[ItemisedCall],
) -> Result<Vec<u8>, RenderError> {
    let view = serde_json::json!({"number":number,"prices":prices,"calls":calls});
    typeset(
        include_str!("../templates/itemisation.typ"),
        view.to_string(),
        number,
        date,
    )
}
