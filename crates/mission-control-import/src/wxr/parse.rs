//! Streaming reader for WXR 1.2. One pass over the bytes: each element is read as it arrives and
//! nothing is kept beyond the model, so memory grows with the export's text, not its markup.

use std::cell::Cell;
use std::io::{self, BufRead, Read};
use std::rc::Rc;

use quick_xml::NsReader;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{Namespace, ResolveResult};

const XML_VERSION: XmlVersion = XmlVersion::Implicit1_0;

use super::{Author, Category, Item, ItemTerm, Meta, Tag, Term, Wxr, WxrError};

const WP_NS_PREFIX: &str = "http://wordpress.org/export/";
const WP_NS_1_2: &str = "http://wordpress.org/export/1.2/";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const CONTENT_NS: &str = "http://purl.org/rss/1.0/modules/content/";
const EXCERPT_NS: &str = "http://wordpress.org/export/1.2/excerpt/";

/// The namespaces WXR uses. Other URIs, and unbound names, are told apart so that `title` (no
/// namespace) is never mistaken for `dc:title`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ns {
    None,
    Wp,
    Dc,
    Content,
    Excerpt,
    Other,
}

/// One event, owned, so the caller can recurse without holding the reader's buffer.
enum Token {
    Start {
        ns: Ns,
        name: String,
        attrs: Vec<(String, String)>,
    },
    End,
    Text(String),
    Eof,
}

/// Counts the lines the reader has consumed, so an error can name its line.
struct LineCounter<R> {
    inner: R,
    newlines: Rc<Cell<u64>>,
}

impl<R> LineCounter<R> {
    fn count(&self, bytes: &[u8]) {
        let found = bytes.iter().filter(|&&b| b == b'\n').count() as u64;
        self.newlines.set(self.newlines.get() + found);
    }
}

impl<R: Read> Read for LineCounter<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count(&buf[..n]);
        Ok(n)
    }
}

impl<R: BufRead> BufRead for LineCounter<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amt: usize) {
        if let Ok(buf) = self.inner.fill_buf() {
            let used = &buf[..amt.min(buf.len())];
            let found = used.iter().filter(|&&b| b == b'\n').count() as u64;
            self.newlines.set(self.newlines.get() + found);
        }
        self.inner.consume(amt);
    }
}

struct Parser<R: BufRead> {
    reader: NsReader<LineCounter<R>>,
    newlines: Rc<Cell<u64>>,
    buf: Vec<u8>,
}

/// Reads a WXR export from a buffered reader.
pub fn parse_reader<R: BufRead>(input: R) -> Result<Wxr, WxrError> {
    let newlines = Rc::new(Cell::new(0));
    let counter = LineCounter {
        inner: input,
        newlines: Rc::clone(&newlines),
    };
    let mut reader = NsReader::from_reader(counter);
    reader.config_mut().expand_empty_elements = true;
    let mut parser = Parser {
        reader,
        newlines,
        buf: Vec::new(),
    };
    parser.document()
}

/// Reads a WXR export from a string.
pub fn parse_str(text: &str) -> Result<Wxr, WxrError> {
    parse_reader(text.as_bytes())
}

impl<R: BufRead> Parser<R> {
    fn line(&self) -> u64 {
        self.newlines.get() + 1
    }

    fn xml_error(&self, message: impl ToString) -> WxrError {
        WxrError::Xml {
            line: self.line(),
            message: message.to_string(),
        }
    }

    /// The next token that carries data. Comments, declarations and processing instructions are
    /// skipped here.
    fn next(&mut self) -> Result<Token, WxrError> {
        loop {
            self.buf.clear();
            let (ns, event) = match self.reader.read_resolved_event_into(&mut self.buf) {
                Ok(pair) => pair,
                Err(e) => return Err(self.xml_error(e)),
            };
            let ns = match ns {
                ResolveResult::Unbound => Ns::None,
                ResolveResult::Bound(Namespace(uri)) => ns_of(uri),
                ResolveResult::Unknown(prefix) => {
                    return Err(self.xml_error(format!("undeclared prefix {prefix:?}")));
                }
            };
            match event {
                Event::Start(start) => {
                    let name = start.local_name().as_ref().to_string();
                    let attrs = read_attributes(&start).map_err(|e| self.xml_error(e))?;
                    return Ok(Token::Start { ns, name, attrs });
                }
                Event::End(_) => return Ok(Token::End),
                Event::Text(text) => {
                    return Ok(Token::Text(text.xml_content(XML_VERSION).into_owned()));
                }
                Event::CData(cdata) => {
                    return Ok(Token::Text(cdata.xml_content(XML_VERSION).into_owned()));
                }
                Event::Eof => return Ok(Token::Eof),
                _ => {}
            }
        }
    }

    fn eof(&self) -> WxrError {
        self.xml_error("unexpected end of file")
    }

    /// Reads the document: the RSS root, then its channel.
    fn document(&mut self) -> Result<Wxr, WxrError> {
        let (ns, name, attrs) = loop {
            match self.next()? {
                Token::Start { ns, name, attrs } => break (ns, name, attrs),
                Token::Text(text) if text.trim().is_empty() => {}
                Token::Text(_) => return Err(not_wxr("text before the root element")),
                _ => return Err(not_wxr("no root element")),
            }
        };
        if ns != Ns::None || name != "rss" {
            return Err(not_wxr("the root element is not rss"));
        }
        check_version(&attrs)?;

        let mut wxr = Wxr::default();
        let mut found_channel = false;
        loop {
            match self.next()? {
                Token::Start {
                    ns: Ns::None, name, ..
                } if name == "channel" => {
                    self.channel(&mut wxr)?;
                    found_channel = true;
                }
                Token::Start { .. } => self.skip()?,
                Token::End => break,
                Token::Text(_) => {}
                Token::Eof => return Err(self.eof()),
            }
        }
        if !found_channel {
            return Err(not_wxr("no channel"));
        }
        Ok(wxr)
    }

    /// Reads the children of `<channel>`, after its start tag, through its end tag.
    fn channel(&mut self, wxr: &mut Wxr) -> Result<(), WxrError> {
        loop {
            match self.next()? {
                Token::Start { ns, name, .. } => match (ns, name.as_str()) {
                    (Ns::None, "title") => wxr.channel.title = self.leaf()?,
                    (Ns::None, "description") => wxr.channel.description = self.leaf()?,
                    (Ns::Wp, "base_site_url") => wxr.channel.base_site_url = self.leaf()?,
                    (Ns::Wp, "base_blog_url") => wxr.channel.base_blog_url = self.leaf()?,
                    (Ns::Wp, "author") => wxr.authors.push(self.author()?),
                    (Ns::Wp, "category") => wxr.categories.push(self.category()?),
                    (Ns::Wp, "tag") => wxr.tags.push(self.tag()?),
                    (Ns::Wp, "term") => wxr.terms.push(self.term()?),
                    (Ns::None, "item") => wxr.items.push(self.item()?),
                    _ => self.skip()?,
                },
                Token::End => return Ok(()),
                Token::Text(_) => {}
                Token::Eof => return Err(self.eof()),
            }
        }
    }

    fn author(&mut self) -> Result<Author, WxrError> {
        let mut author = Author::default();
        self.each_child(|p, ns, name, _| {
            match (ns, name) {
                (Ns::Wp, "author_id") => author.author_id = p.number("wp:author_id")?,
                (Ns::Wp, "author_login") => author.login = p.leaf()?,
                (Ns::Wp, "author_email") => author.email = p.leaf()?,
                (Ns::Wp, "author_display_name") => author.display_name = p.leaf()?,
                (Ns::Wp, "author_first_name") => author.first_name = p.leaf()?,
                (Ns::Wp, "author_last_name") => author.last_name = p.leaf()?,
                _ => p.skip()?,
            }
            Ok(())
        })?;
        Ok(author)
    }

    fn category(&mut self) -> Result<Category, WxrError> {
        let mut category = Category::default();
        self.each_child(|p, ns, name, _| {
            match (ns, name) {
                (Ns::Wp, "term_id") => category.term_id = p.number("wp:term_id")?,
                (Ns::Wp, "category_nicename") => category.nicename = p.leaf()?,
                (Ns::Wp, "category_parent") => category.parent = p.leaf()?,
                (Ns::Wp, "cat_name") => category.name = p.leaf()?,
                (Ns::Wp, "category_description") => category.description = p.leaf()?,
                (Ns::Wp, "termmeta") => category.meta.push(p.meta_row()?),
                _ => p.skip()?,
            }
            Ok(())
        })?;
        Ok(category)
    }

    fn tag(&mut self) -> Result<Tag, WxrError> {
        let mut tag = Tag::default();
        self.each_child(|p, ns, name, _| {
            match (ns, name) {
                (Ns::Wp, "term_id") => tag.term_id = p.number("wp:term_id")?,
                (Ns::Wp, "tag_slug") => tag.slug = p.leaf()?,
                (Ns::Wp, "tag_name") => tag.name = p.leaf()?,
                (Ns::Wp, "tag_description") => tag.description = p.leaf()?,
                (Ns::Wp, "termmeta") => tag.meta.push(p.meta_row()?),
                _ => p.skip()?,
            }
            Ok(())
        })?;
        Ok(tag)
    }

    fn term(&mut self) -> Result<Term, WxrError> {
        let mut term = Term::default();
        self.each_child(|p, ns, name, _| {
            match (ns, name) {
                (Ns::Wp, "term_id") => term.term_id = p.number("wp:term_id")?,
                (Ns::Wp, "term_taxonomy") => term.taxonomy = p.leaf()?,
                (Ns::Wp, "term_slug") => term.slug = p.leaf()?,
                (Ns::Wp, "term_parent") => term.parent = p.leaf()?,
                (Ns::Wp, "term_name") => term.name = p.leaf()?,
                (Ns::Wp, "term_description") => term.description = p.leaf()?,
                (Ns::Wp, "termmeta") => term.meta.push(p.meta_row()?),
                _ => p.skip()?,
            }
            Ok(())
        })?;
        Ok(term)
    }

    fn item(&mut self) -> Result<Item, WxrError> {
        let mut item = Item::default();
        self.each_child(|p, ns, name, attrs| {
            match (ns, name) {
                (Ns::None, "title") => item.title = p.leaf()?,
                (Ns::None, "link") => item.link = p.leaf()?,
                (Ns::None, "guid") => item.guid = p.leaf()?,
                (Ns::None, "category") => {
                    let term = ItemTerm {
                        domain: attr(&attrs, "domain"),
                        nicename: attr(&attrs, "nicename"),
                        name: p.leaf()?,
                    };
                    item.terms.push(term);
                }
                (Ns::Dc, "creator") => item.creator = p.leaf()?,
                (Ns::Content, "encoded") => item.content = p.leaf()?,
                (Ns::Excerpt, "encoded") => item.excerpt = p.leaf()?,
                (Ns::Wp, "post_id") => item.post_id = p.number("wp:post_id")?,
                (Ns::Wp, "post_date") => item.post_date = p.leaf()?,
                (Ns::Wp, "post_date_gmt") => item.post_date_gmt = p.leaf()?,
                (Ns::Wp, "post_modified") => item.post_modified = p.leaf()?,
                (Ns::Wp, "post_modified_gmt") => item.post_modified_gmt = p.leaf()?,
                (Ns::Wp, "comment_status") => item.comment_status = p.leaf()?,
                (Ns::Wp, "ping_status") => item.ping_status = p.leaf()?,
                (Ns::Wp, "post_name") => item.post_name = p.leaf()?,
                (Ns::Wp, "status") => item.status = p.leaf()?,
                (Ns::Wp, "post_parent") => item.post_parent = p.number("wp:post_parent")?,
                (Ns::Wp, "menu_order") => item.menu_order = p.number("wp:menu_order")?,
                (Ns::Wp, "post_type") => item.post_type = p.leaf()?,
                (Ns::Wp, "post_password") => item.post_password = p.leaf()?,
                (Ns::Wp, "is_sticky") => item.is_sticky = p.leaf()? == "1",
                (Ns::Wp, "attachment_url") => item.attachment_url = p.leaf()?,
                (Ns::Wp, "postmeta") => item.meta.push(p.meta_row()?),
                (Ns::Wp, "comment") => {
                    p.skip()?;
                    item.comment_count += 1;
                }
                _ => p.skip()?,
            }
            Ok(())
        })?;
        Ok(item)
    }

    /// Reads a `wp:postmeta` or `wp:termmeta` element: its `meta_key` and `meta_value`.
    fn meta_row(&mut self) -> Result<Meta, WxrError> {
        let mut meta = Meta::default();
        self.each_child(|p, ns, name, _| {
            match (ns, name) {
                (Ns::Wp, "meta_key") => meta.key = p.leaf()?,
                (Ns::Wp, "meta_value") => meta.value = p.leaf()?,
                _ => p.skip()?,
            }
            Ok(())
        })?;
        Ok(meta)
    }
}

impl<R: BufRead> Parser<R> {
    /// Calls `f` for each child of the element just started, until its end tag. `f` must read
    /// the child, or skip it, before it returns.
    fn each_child(
        &mut self,
        mut f: impl FnMut(&mut Self, Ns, &str, Vec<(String, String)>) -> Result<(), WxrError>,
    ) -> Result<(), WxrError> {
        loop {
            match self.next()? {
                Token::Start { ns, name, attrs } => f(self, ns, &name, attrs)?,
                Token::End => return Ok(()),
                Token::Text(_) => {}
                Token::Eof => return Err(self.eof()),
            }
        }
    }

    /// The text of the element just started, through its end tag. Nested elements are skipped.
    fn leaf(&mut self) -> Result<String, WxrError> {
        let mut out = String::new();
        loop {
            match self.next()? {
                Token::Text(text) => out.push_str(&text),
                Token::Start { .. } => self.skip()?,
                Token::End => return Ok(out),
                Token::Eof => return Err(self.eof()),
            }
        }
    }

    /// An integer element. Empty is 0, as WordPress writes 0 for a missing parent or order.
    fn number(&mut self, element: &str) -> Result<i64, WxrError> {
        let line = self.line();
        let text = self.leaf()?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(0);
        }
        trimmed.parse::<i64>().map_err(|_| WxrError::InvalidValue {
            line,
            element: element.to_string(),
            value: text.clone(),
        })
    }

    /// Skips the element just started, and everything in it, through its end tag.
    fn skip(&mut self) -> Result<(), WxrError> {
        let mut depth = 0usize;
        loop {
            match self.next()? {
                Token::Start { .. } => depth += 1,
                Token::End if depth == 0 => return Ok(()),
                Token::End => depth -= 1,
                Token::Text(_) => {}
                Token::Eof => return Err(self.eof()),
            }
        }
    }
}

fn read_attributes(start: &BytesStart<'_>) -> Result<Vec<(String, String)>, quick_xml::Error> {
    let mut out = Vec::new();
    for attr in start.attributes() {
        let attr = attr?;
        let value = attr.normalized_value(XML_VERSION)?;
        out.push((attr.key.as_ref().to_string(), value.into_owned()));
    }
    Ok(out)
}

fn ns_of(uri: &str) -> Ns {
    match uri {
        WP_NS_1_2 => Ns::Wp,
        DC_NS => Ns::Dc,
        CONTENT_NS => Ns::Content,
        EXCERPT_NS => Ns::Excerpt,
        _ => Ns::Other,
    }
}

/// The root must declare the WordPress export namespace, and it must be 1.2. The excerpt
/// namespace also starts with the export prefix, so it is not a version.
fn check_version(attrs: &[(String, String)]) -> Result<(), WxrError> {
    let mut other_version = None;
    for (key, value) in attrs {
        if !key.starts_with("xmlns") {
            continue;
        }
        if value == WP_NS_1_2 {
            return Ok(());
        }
        if let Some(rest) = value
            .strip_prefix(WP_NS_PREFIX)
            .filter(|_| value != EXCERPT_NS)
        {
            other_version = Some(rest.trim_end_matches('/').to_string());
        }
    }
    match other_version {
        Some(version) => Err(WxrError::UnsupportedVersion { version }),
        None => Err(not_wxr("no WordPress export namespace on the root")),
    }
}

fn not_wxr(message: &str) -> WxrError {
    WxrError::NotWxr {
        message: message.to_string(),
    }
}

fn attr(attrs: &[(String, String)], key: &str) -> String {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .unwrap_or_default()
}
