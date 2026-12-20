// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The invoice PDF: PDF/A-3b from a Typst template with the CII XML attached
//! as `factur-x.xml` (relationship Alternative) and the Factur-X/ZUGFeRD
//! metadata (profile EN 16931) in the XMP, so it is an electronic invoice and
//! a normal PDF at once.
//!
//! The template is `assets/invoice/rechnung.typ` (built in); a file
//! `vorlage/rechnung.typ` in the invoice folder replaces it, so the layout can
//! be adapted without a new ElagER. The template sees the variable `data`
//! (from `data.json`, see `einvoice::template_data`) and, when the company has
//! one, the logo as file `data.logo`. The font is Liberation Sans (SIL OFL
//! 1.1), a package dependency (`fonts-liberation`, `liberation-sans-fonts`):
//! only its files are loaded, from the folder of `[Rechnung] Schriftordner`
//! or the first of [`FONT_DIRS`] that has them, never other system fonts, so
//! every server renders the same PDF. Without it nothing is rendered (never a
//! fallback font).
//!
//! Typst writes the XMP itself and has no way to add the Factur-X properties;
//! they are added afterwards as an incremental update of the metadata stream
//! (allowed by PDF/A; the original bytes stay unchanged in front).

use anyhow::{anyhow, bail, Result};
use chrono::{Datelike, NaiveDate};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use typst::diag::{FileError, FileResult, Severity};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};

/// The built-in template.
pub const DEFAULT_TEMPLATE: &str = include_str!("../../assets/invoice/rechnung.typ");
/// The built-in template of purchase orders (`domain::purchase_order`).
pub const ORDER_TEMPLATE: &str = include_str!("../../assets/invoice/bestellung.typ");
/// The built-in template of offers (`domain::offer`).
pub const OFFER_TEMPLATE: &str = include_str!("../../assets/invoice/angebot.typ");
/// The built-in template of order confirmations to customers (`domain::customer_ab`).
pub const CUSTOMER_AB_TEMPLATE: &str = include_str!("../../assets/invoice/auftragsbestaetigung.typ");
/// The built-in template of own receipts and contributions in kind (`domain::ownreceipt`).
pub const OWN_RECEIPT_TEMPLATE: &str = include_str!("../../assets/invoice/eigenbeleg.typ");
/// Name of the attached XML (Factur-X 1.0 / ZUGFeRD 2.1 and later).
pub const XML_NAME: &str = "factur-x.xml";

/// Family name the template uses.
pub const FONT_FAMILY: &str = "Liberation Sans";
/// Where the distributions install Liberation Sans (Debian/Ubuntu, Fedora/RHEL).
pub const FONT_DIRS: &[&str] = &["/usr/share/fonts/truetype/liberation", "/usr/share/fonts/liberation-sans", "/usr/share/fonts/liberation-sans-fonts"];
/// Message when the font is missing (issuing stops, nothing else is used).
pub const FONT_MISSING: &str = "Schrift Liberation Sans nicht gefunden (Paket fonts-liberation installieren oder [Rechnung] Schriftordner setzen)";

static FONT_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Sets the font folder of `[Rechnung] Schriftordner` (once, at start).
pub fn set_font_dir(dir: PathBuf) {
    let _ = FONT_DIR.set(dir);
}

/// The loaded font files.
pub struct Fonts {
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    pub dir: PathBuf,
}

/// Liberation Sans files (`LiberationSans-*.ttf`, not Narrow) of `dir`.
fn load_fonts(dir: &Path) -> Option<Fonts> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            n.starts_with("LiberationSans-") && n.to_ascii_lowercase().ends_with(".ttf")
        })
        .collect();
    files.sort();
    let fonts: Vec<Font> = files.iter().filter_map(|p| std::fs::read(p).ok()).flat_map(|d| Font::iter(Bytes::new(d))).collect();
    let book = FontBook::from_fonts(&fonts);
    // regular face of the family present?
    book.select_family(&FONT_FAMILY.to_lowercase()).next()?;
    Some(Fonts { book: LazyHash::new(book), fonts, dir: dir.to_path_buf() })
}

/// The invoice font, loaded on first use; a missing font is looked for again
/// on the next call (installing the package needs no restart).
pub fn fonts() -> Result<Arc<Fonts>> {
    static F: Mutex<Option<Arc<Fonts>>> = Mutex::new(None);
    let mut g = F.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = g.as_ref() {
        return Ok(f.clone());
    }
    let dirs: Vec<PathBuf> = match FONT_DIR.get() {
        Some(d) => vec![d.clone()],
        None => FONT_DIRS.iter().map(PathBuf::from).collect(),
    };
    let f = Arc::new(dirs.iter().find_map(|d| load_fonts(d)).ok_or_else(|| anyhow!(FONT_MISSING))?);
    *g = Some(f.clone());
    Ok(f)
}

/// Folder of the invoice font, or the message why there is none (for /api/info).
pub fn font_status() -> std::result::Result<PathBuf, String> {
    fonts().map(|f| f.dir.clone()).map_err(|e| e.to_string())
}

fn file_id(path: &str) -> FileId {
    RootedPath::new(VirtualRoot::Project, VirtualPath::new(path).expect("valid virtual path")).intern()
}

/// A logo picture for the template.
pub struct Logo {
    pub bytes: Vec<u8>,
    /// png, jpg, svg …
    pub ext: String,
}

struct InvoiceWorld {
    fonts: Arc<Fonts>,
    library: LazyHash<Library>,
    main: Source,
    files: HashMap<FileId, Bytes>,
    today: NaiveDate,
}

impl World for InvoiceWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }
    fn book(&self) -> &LazyHash<FontBook> {
        &self.fonts.book
    }
    fn main(&self) -> FileId {
        self.main.id()
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            return Ok(self.main.clone());
        }
        let b = self.file(id)?;
        let text = std::str::from_utf8(&b).map_err(|_| FileError::InvalidUtf8)?;
        Ok(Source::new(id, text.to_string()))
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main.id() {
            return Ok(Bytes::from_string(self.main.text().to_string()));
        }
        self.files.get(&id).cloned().ok_or_else(|| FileError::NotFound(id.vpath().get_without_slash().into()))
    }
    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.fonts.get(index).cloned()
    }
    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        Datetime::from_ymd(self.today.year(), self.today.month() as u8, self.today.day() as u8)
    }
}

/// Renders the invoice: `data` is the template data (`einvoice::template_data`),
/// `xml` the CII XML. Returns the PDF/A-3b with the XML attached and the
/// Factur-X metadata. CPU-bound (call it from a blocking task).
pub fn render(template: &str, data: &serde_json::Value, xml: &str, logo: Option<&Logo>, date: NaiveDate) -> Result<Vec<u8>> {
    let pdf = compile(template, data, Mode::Invoice(xml), logo, date)?;
    add_facturx_xmp(&pdf)
}

/// Renders a draft for viewing: a plain PDF with "ENTWURF" across every page
/// and no XML attached, so it can never be read in as an electronic invoice.
pub fn render_draft(template: &str, data: &serde_json::Value, logo: Option<&Logo>, date: NaiveDate) -> Result<Vec<u8>> {
    compile(template, data, Mode::Draft, logo, date)
}

/// Renders a plain PDF (no PDF/A, no XML, no watermark): the purchase order
/// as sent. The template sees `data` like the invoice template.
pub fn render_plain(template: &str, data: &serde_json::Value, logo: Option<&Logo>, date: NaiveDate) -> Result<Vec<u8>> {
    compile(template, data, Mode::Plain, logo, date)
}

/// What [`compile`] makes.
#[derive(Clone, Copy)]
enum Mode<'a> {
    /// PDF/A-3b with this CII XML attached
    Invoice(&'a str),
    /// plain PDF with "ENTWURF" across every page
    Draft,
    /// plain PDF
    Plain,
}

fn compile(template: &str, data: &serde_json::Value, mode: Mode<'_>, logo: Option<&Logo>, date: NaiveDate) -> Result<Vec<u8>> {
    let fonts = fonts()?;
    let mut data = data.clone();
    let mut files = HashMap::new();
    if let Some(l) = logo {
        let name = format!("logo.{}", l.ext);
        files.insert(file_id(&name), Bytes::new(l.bytes.clone()));
        data["logo"] = serde_json::Value::String(name);
    }
    files.insert(file_id("data.json"), Bytes::from_string(serde_json::to_string(&data)?));
    // the document metadata and the attachment are ElagER's part: a changed
    // template cannot lose the electronic invoice
    let main = match mode {
        Mode::Invoice(xml) => {
            files.insert(file_id(XML_NAME), Bytes::from_string(xml.to_string()));
            format!(
                "#let data = json(\"data.json\")\n\
                 #set document(title: data.titel, author: data.verkaeufer.name)\n\
                 {template}\n\
                 #pdf.attach(\"{XML_NAME}\", relationship: \"alternative\", mime-type: \"text/xml\", \
                 description: \"Rechnung als E-Rechnung (ZUGFeRD/Factur-X, Profil EN 16931)\")\n"
            )
        }
        // the watermark is set before the template: its own page rule keeps it
        Mode::Draft => format!(
            "#let data = json(\"data.json\")\n\
             #set document(title: \"Entwurf – \" + data.titel, author: data.verkaeufer.name)\n\
             #set page(foreground: place(center + horizon, rotate(-40deg, text(size: 96pt, fill: rgb(200, 0, 0, 60), weight: \"bold\")[ENTWURF])))\n\
             {template}\n"
        ),
        Mode::Plain => format!(
            "#let data = json(\"data.json\")\n\
             #set document(title: data.titel, author: data.verkaeufer.name)\n\
             {template}\n"
        ),
    };
    let world = InvoiceWorld {
        fonts,
        library: LazyHash::new(Library::builder().build()),
        main: Source::new(file_id("main.typ"), main),
        files,
        today: date,
    };
    let compiled = typst::compile::<typst_layout::PagedDocument>(&world);
    let doc = compiled.output.map_err(|errs| anyhow!("Rechnungsvorlage fehlerhaft: {}", messages(&errs)))?;
    let wanted: &[typst_pdf::PdfStandard] = if matches!(mode, Mode::Invoice(_)) { &[typst_pdf::PdfStandard::A_3b] } else { &[] };
    let standards = typst_pdf::PdfStandards::new(wanted).map_err(|e| anyhow!("PDF/A-3b nicht einstellbar: {}", e.message()))?;
    let ts = Datetime::from_ymd_hms(date.year(), date.month() as u8, date.day() as u8, 0, 0, 0).map(typst_pdf::Timestamp::new_utc);
    let opts = typst_pdf::PdfOptions { standards, timestamp: ts, ..Default::default() };
    let pdf = typst_pdf::pdf(&doc, &opts).map_err(|errs| anyhow!("PDF/A-3 nicht erzeugbar: {}", messages(&errs)))?;
    comemo::evict(0);
    Ok(pdf)
}

fn messages(errs: &[typst::diag::SourceDiagnostic]) -> String {
    errs.iter()
        .filter(|e| e.severity == Severity::Error)
        .map(|e| {
            let hints: String = e.hints.iter().map(|h| format!(" ({})", h.v)).collect();
            format!("{}{hints}", e.message)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

const FX_NS: &str = "urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#";

/// The Factur-X properties (`fx:`).
fn facturx_description() -> String {
    format!(
        "<rdf:Description rdf:about=\"\" xmlns:fx=\"{FX_NS}\">\
         <fx:DocumentType>INVOICE</fx:DocumentType><fx:DocumentFileName>{XML_NAME}</fx:DocumentFileName>\
         <fx:Version>1.0</fx:Version><fx:ConformanceLevel>EN 16931</fx:ConformanceLevel></rdf:Description>\n"
    )
}

/// The PDF/A extension schema describing the `fx:` properties (one `rdf:li`
/// of `pdfaExtension:schemas`).
fn facturx_schema() -> String {
    let prop = |name: &str, desc: &str| {
        format!(
            "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>{name}</pdfaProperty:name>\
             <pdfaProperty:valueType>Text</pdfaProperty:valueType><pdfaProperty:category>external</pdfaProperty:category>\
             <pdfaProperty:description>{desc}</pdfaProperty:description></rdf:li>"
        )
    };
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Factur-X PDFA Extension Schema</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>{FX_NS}</pdfaSchema:namespaceURI><pdfaSchema:prefix>fx</pdfaSchema:prefix>\
         <pdfaSchema:property><rdf:Seq>{}{}{}{}</rdf:Seq></pdfaSchema:property></rdf:li>",
        prop("DocumentFileName", "The name of the embedded XML document"),
        prop("DocumentType", "The type of the hybrid document in capital letters, e.g. INVOICE or ORDER"),
        prop("Version", "The actual version of the standard applying to the embedded XML document"),
        prop("ConformanceLevel", "The conformance level of the embedded XML document"),
    )
}

/// The XMP with the Factur-X properties and their schema: the schema joins an
/// existing `pdfaExtension:schemas` list (a second list would be a duplicate
/// property), else a new one is added.
fn facturx_xmp(xmp: &str) -> Result<String> {
    let end = xmp.rfind("</rdf:RDF>").ok_or_else(|| anyhow!("XMP ohne rdf:RDF"))?;
    const LIST_END: &str = "</rdf:Bag></pdfaExtension:schemas>";
    let with_schema = match xmp.find(LIST_END) {
        Some(at) if xmp.matches("pdfaExtension:schemas>").count() == 2 => format!("{}{}{}", &xmp[..at], facturx_schema(), &xmp[at..]),
        Some(_) => bail!("XMP mit mehreren Erweiterungsschema-Listen"),
        None => format!(
            "{}<rdf:Description rdf:about=\"\" xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" \
             xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\">\
             <pdfaExtension:schemas><rdf:Bag>{}</rdf:Bag></pdfaExtension:schemas></rdf:Description>\n{}",
            &xmp[..end],
            facturx_schema(),
            &xmp[end..]
        ),
    };
    let end = with_schema.rfind("</rdf:RDF>").expect("kept");
    Ok(format!("{}{}{}", &with_schema[..end], facturx_description(), &with_schema[end..]))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

/// Number after `key` in a dictionary text (`/Metadata 12 0 R` → 12).
fn ref_after(dict: &str, key: &str) -> Option<u32> {
    let i = dict.find(key)? + key.len();
    dict[i..].split_whitespace().next()?.parse().ok()
}

/// Adds the Factur-X properties to the XMP of a PDF written by Typst (classic
/// cross-reference table): appends a new version of the metadata stream, a
/// cross-reference section for it and a trailer pointing back (`/Prev`).
pub fn add_facturx_xmp(pdf: &[u8]) -> Result<Vec<u8>> {
    let tail_at = rfind(pdf, b"trailer").ok_or_else(|| anyhow!("PDF ohne Trailer"))?;
    let tail = std::str::from_utf8(&pdf[tail_at..]).map_err(|_| anyhow!("PDF-Trailer ist kein Text"))?;
    let dict_start = tail.find("<<").ok_or_else(|| anyhow!("PDF-Trailer ohne Wörterbuch"))?;
    let dict_end = tail.rfind(">>").ok_or_else(|| anyhow!("PDF-Trailer ohne Wörterbuch"))?;
    let dict = &tail[dict_start + 2..dict_end];
    if dict.contains("/Prev") {
        bail!("PDF wurde schon fortgeschrieben");
    }
    let prev: usize = tail
        .split("startxref")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("PDF ohne startxref"))?;
    let root = ref_after(dict, "/Root").ok_or_else(|| anyhow!("PDF-Trailer ohne /Root"))?;
    let cat_at = find(pdf, format!("\n{root} 0 obj").as_bytes()).ok_or_else(|| anyhow!("Katalog {root} nicht gefunden"))?;
    let cat_end = cat_at + find(&pdf[cat_at..], b"endobj").ok_or_else(|| anyhow!("Katalog ohne endobj"))?;
    let catalog = String::from_utf8_lossy(&pdf[cat_at..cat_end]);
    let meta = ref_after(&catalog, "/Metadata").ok_or_else(|| anyhow!("PDF ohne XMP-Metadaten"))?;
    let obj_at = find(pdf, format!("\n{meta} 0 obj").as_bytes()).ok_or_else(|| anyhow!("Metadaten {meta} nicht gefunden"))?;
    let s_at = obj_at + find(&pdf[obj_at..], b"stream").ok_or_else(|| anyhow!("Metadaten ohne Stream"))? + b"stream".len();
    let s_at = s_at + if pdf[s_at..].starts_with(b"\r\n") { 2 } else { 1 };
    let e_at = s_at + find(&pdf[s_at..], b"endstream").ok_or_else(|| anyhow!("Metadaten ohne endstream"))?;
    let header = std::str::from_utf8(&pdf[obj_at..s_at]).unwrap_or_default();
    if header.contains("/Filter") {
        bail!("XMP-Metadaten sind komprimiert");
    }
    let xmp = std::str::from_utf8(&pdf[s_at..e_at]).map_err(|_| anyhow!("XMP ist kein UTF-8"))?;
    if xmp.contains(FX_NS) {
        bail!("XMP enthält Factur-X schon");
    }
    let new_xmp = facturx_xmp(xmp)?;

    let mut out = pdf.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let offset = out.len();
    out.extend_from_slice(
        format!("{meta} 0 obj\n<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n", new_xmp.len()).as_bytes(),
    );
    out.extend_from_slice(new_xmp.as_bytes());
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let xref_at = out.len();
    let entries = dict.trim();
    out.extend_from_slice(
        format!("xref\n{meta} 1\n{offset:010} 00000 n \ntrailer\n<<\n  {entries}\n  /Prev {prev}\n>>\nstartxref\n{xref_at}\n%%EOF\n")
            .as_bytes(),
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xmp_update_appends_new_version() {
        let pdf = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n1 0 obj\n<< /Type /Metadata /Subtype /XML /Length 30 >>\nstream\n<x:xmpmeta><rdf:RDF></rdf:RDF></x:xmpmeta>\nendstream\nendobj\n2 0 obj\n<< /Type /Catalog /Metadata 1 0 R >>\nendobj\nxref\n0 3\n0000000000 65535 f \ntrailer\n<<\n  /Size 3\n  /Root 2 0 R\n  /ID [<AB> <CD>]\n>>\nstartxref\n120\n%%EOF";
        let out = add_facturx_xmp(pdf).unwrap();
        assert!(out.starts_with(pdf), "original bytes stay in front");
        let tail = String::from_utf8_lossy(&out[pdf.len()..]);
        assert!(tail.contains("1 0 obj"), "{tail}");
        assert!(tail.contains("<fx:ConformanceLevel>EN 16931</fx:ConformanceLevel>"), "{tail}");
        assert!(tail.contains("/Prev 120"), "{tail}");
        assert!(tail.contains("/ID [<AB> <CD>]"), "{tail}");
        assert!(tail.trim_end().ends_with("%%EOF"));
        // a second update is refused
        assert!(add_facturx_xmp(&out).is_err());
    }

    #[test]
    fn schema_joins_existing_list() {
        let xmp = "<rdf:RDF><rdf:Description><pdfaExtension:schemas><rdf:Bag><rdf:li>a</rdf:li></rdf:Bag></pdfaExtension:schemas></rdf:Description></rdf:RDF>";
        let out = facturx_xmp(xmp).unwrap();
        assert_eq!(out.matches("pdfaExtension:schemas>").count(), 2);
        assert!(out.contains("<rdf:li>a</rdf:li><rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Factur-X"));
        assert!(out.contains("<fx:DocumentFileName>factur-x.xml</fx:DocumentFileName>"));
    }
}
