//! Feeds, written as WordPress's `feed-rss2.php`, `feed-rss2-comments.php`, `feed-atom.php`,
//! `feed-rdf.php` and `feed-rss.php` write them:
//!
//! - **RSS 2.0** ([`rss2`]): the channel's title, links, description, build date, language and
//!   syndication hints, then one `item` per post with its title, link, creator, `pubDate`,
//!   categories, `guid`, description and `content:encoded`;
//! - **Atom** ([`atom`]): the feed's title, subtitle, `updated`, links and `id`, then one `entry`
//!   per post with its author, title, link, `id`, `updated`, `published`, categories, `summary`
//!   and `content`;
//! - **RDF** (RSS 1.0, [`rdf`]): the channel with its `rdf:Seq` of items, then one `item` per post
//!   with `dc:creator`, `dc:date`, `dc:subject`, description and `content:encoded`;
//! - **RSS 0.92** ([`rss092`]): the channel, then one `item` per post with title, description and
//!   link.
//!
//! The text of a post's body goes in the item unless the site's feeds show excerpts
//! (`rss_use_excerpt`): the writers leave `content` out when [`Item::content`] is `None`.
//!
//! This module only writes the XML from values the front end has read; the routing decides what
//! the feed is of (see [`Resolved::Feed`](super::Resolved::Feed)).

use std::fmt::Write;

use crate::text::escape_html;

/// The `Content-Type` of an RSS 2.0 feed (`feed_content_type( 'rss2' )` and the blog charset).
pub const RSS2_CONTENT_TYPE: &str = "application/rss+xml; charset=UTF-8";

/// The `Content-Type` of an Atom feed.
pub const ATOM_CONTENT_TYPE: &str = "application/atom+xml; charset=UTF-8";

/// The `Content-Type` of an RDF feed.
pub const RDF_CONTENT_TYPE: &str = "application/rdf+xml; charset=UTF-8";

/// The format of a feed, WordPress's feed type (`rss2`, `atom`, `rdf`, `rss`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FeedFormat {
    /// RSS 2.0, the default feed.
    #[default]
    Rss2,
    /// Atom 1.0.
    Atom,
    /// RDF, RSS 1.0.
    Rdf,
    /// RSS 0.92 (`feed=rss`).
    Rss,
}

impl FeedFormat {
    /// The feed type's name, as it is in a feed address.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Rss2 => "rss2",
            Self::Atom => "atom",
            Self::Rdf => "rdf",
            Self::Rss => "rss",
        }
    }

    /// The feed type named `slug` (`feed_content_type`'s keys), without the `feed` and `rss2`
    /// aliases of the default.
    pub fn parse(slug: &str) -> Option<Self> {
        match slug {
            "rss2" | "feed" => Some(Self::Rss2),
            "atom" => Some(Self::Atom),
            "rdf" => Some(Self::Rdf),
            "rss" => Some(Self::Rss),
            _ => None,
        }
    }

    /// The `Content-Type` (`feed_content_type` and the blog charset).
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Rss2 | Self::Rss => RSS2_CONTENT_TYPE,
            Self::Atom => ATOM_CONTENT_TYPE,
            Self::Rdf => RDF_CONTENT_TYPE,
        }
    }
}

/// A feed's channel: what `feed-rss2.php` prints before the items.
#[derive(Debug, Clone)]
pub(super) struct Channel {
    /// `wp_title_rss`, or the comments feed's title.
    pub title: String,
    /// The feed's own address (`self_link`).
    pub self_link: String,
    /// `bloginfo_rss( 'url' )`, or the post's link for the comments feed of one post.
    pub link: String,
    /// `bloginfo_rss( 'description' )`.
    pub description: String,
    /// `get_feed_build_date( 'r' )`, empty when the site has no posts.
    pub build_date: String,
    /// `bloginfo_rss( 'language' )`; the comments feed has none.
    pub language: Option<String>,
    /// The build date as `Y-m-d\TH:i:s\Z`, for Atom and RDF; empty when the site has no posts.
    pub updated: String,
    /// The Atom feed's address (`bloginfo( 'atom_url' )`), its `id`.
    pub atom_url: String,
}

/// One item of a posts feed.
#[derive(Debug, Clone)]
pub(super) struct Item {
    /// The title, as text.
    pub title: String,
    /// The permalink.
    pub link: String,
    /// The author's display name.
    pub creator: String,
    /// `D, d M Y H:i:s +0000`, in UTC.
    pub pub_date: String,
    /// The category names, then the tag names, without repeats.
    pub categories: Vec<String>,
    /// The `guid`, a link that is not a permalink (`?p=ID`).
    pub guid: String,
    /// The excerpt.
    pub description: String,
    /// The filtered content; empty for a protected post, whose excerpt stands in. `None` when
    /// the site's feeds show excerpts (`rss_use_excerpt`): the content is left out.
    pub content: Option<String>,
    /// When the post was published (UTC), `Y-m-d\TH:i:s\Z`.
    pub published: String,
    /// When the post was last changed (UTC), `Y-m-d\TH:i:s\Z`.
    pub updated: String,
}

/// Text for an element's content or an attribute: `&`, `<`, `>` and quotes escaped.
fn text(value: &str) -> String {
    escape_html(value)
}

/// `value` as the content of a CDATA section: a `]]>` inside it would end the section.
fn cdata(value: &str) -> String {
    format!("<![CDATA[{}]]>", value.replace("]]>", "]]&gt;"))
}

/// The RSS 2.0 document of `channel` and its `items`.
pub(super) fn rss2(channel: &Channel, items: &[Item], comments: bool) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(
        "<rss version=\"2.0\"\n\
         \txmlns:content=\"http://purl.org/rss/1.0/modules/content/\"\n\
         \txmlns:wfw=\"http://wellformedweb.org/CommentAPI/\"\n\
         \txmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n\
         \txmlns:atom=\"http://www.w3.org/2005/Atom\"\n\
         \txmlns:sy=\"http://purl.org/rss/1.0/modules/syndication/\"\n\
         \txmlns:slash=\"http://purl.org/rss/1.0/modules/slash/\"\n\
         >\n\n<channel>\n",
    );
    let _ = writeln!(xml, "\t<title>{}</title>", text(&channel.title));
    let _ = writeln!(
        xml,
        "\t<atom:link href=\"{}\" rel=\"self\" type=\"application/rss+xml\" />",
        text(&channel.self_link)
    );
    let _ = writeln!(xml, "\t<link>{}</link>", text(&channel.link));
    let _ = writeln!(
        xml,
        "\t<description>{}</description>",
        text(&channel.description)
    );
    let _ = writeln!(
        xml,
        "\t<lastBuildDate>{}</lastBuildDate>",
        text(&channel.build_date)
    );
    if let Some(language) = &channel.language {
        let _ = writeln!(xml, "\t<language>{}</language>", text(language));
    }
    xml.push_str(
        "\t<sy:updatePeriod>\n\thourly\n\t</sy:updatePeriod>\n\
         \t<sy:updateFrequency>\n\t1\n\t</sy:updateFrequency>\n",
    );
    if !comments {
        for item in items {
            write_item(&mut xml, item);
        }
    }
    xml.push_str("</channel>\n</rss>\n");
    xml
}

fn write_item(xml: &mut String, item: &Item) {
    xml.push_str("\t<item>\n");
    let _ = writeln!(xml, "\t\t<title>{}</title>", text(&item.title));
    let _ = writeln!(xml, "\t\t<link>{}</link>", text(&item.link));
    let _ = writeln!(xml, "\t\t<dc:creator>{}</dc:creator>", cdata(&item.creator));
    let _ = writeln!(xml, "\t\t<pubDate>{}</pubDate>", item.pub_date);
    for category in &item.categories {
        let _ = writeln!(xml, "\t\t<category>{}</category>", cdata(category));
    }
    let _ = writeln!(
        xml,
        "\t\t<guid isPermaLink=\"false\">{}</guid>",
        text(&item.guid)
    );
    let _ = writeln!(
        xml,
        "\t\t<description>{}</description>",
        cdata(&item.description)
    );
    if let Some(content) = &item.content {
        let content = if content.is_empty() {
            &item.description
        } else {
            content
        };
        let _ = writeln!(
            xml,
            "\t\t<content:encoded>{}</content:encoded>",
            cdata(content)
        );
    }
    xml.push_str("\t</item>\n");
}

/// The Atom document (`feed-atom.php`). The comments feed has no entries.
pub(super) fn atom(channel: &Channel, items: &[Item], comments: bool) -> String {
    let language = channel.language.as_deref().unwrap_or("en-US");
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = write!(
        xml,
        "<feed\n\txmlns=\"http://www.w3.org/2005/Atom\"\n\
         \txmlns:thr=\"http://purl.org/syndication/thread/1.0\"\n\
         \txml:lang=\"{}\"\n\t>\n",
        text(language)
    );
    let _ = writeln!(
        xml,
        "\t<title type=\"text\">{}</title>",
        text(&channel.title)
    );
    let _ = writeln!(
        xml,
        "\t<subtitle type=\"text\">{}</subtitle>\n",
        text(&channel.description)
    );
    let _ = writeln!(xml, "\t<updated>{}</updated>\n", text(&channel.updated));
    let _ = writeln!(
        xml,
        "\t<link rel=\"alternate\" type=\"text/html\" href=\"{}\" />",
        text(&channel.link)
    );
    let _ = writeln!(xml, "\t<id>{}</id>", text(&channel.atom_url));
    let _ = writeln!(
        xml,
        "\t<link rel=\"self\" type=\"application/atom+xml\" href=\"{}\" />\n",
        text(&channel.self_link)
    );
    if !comments {
        for item in items {
            write_atom_entry(&mut xml, channel, item);
        }
    }
    xml.push_str("</feed>\n");
    xml
}

fn write_atom_entry(xml: &mut String, channel: &Channel, item: &Item) {
    xml.push_str("\t<entry>\n");
    let _ = writeln!(
        xml,
        "\t\t<author>\n\t\t\t<name>{}</name>\n\t\t</author>\n",
        text(&item.creator)
    );
    let _ = writeln!(
        xml,
        "\t\t<title type=\"html\">{}</title>",
        cdata(&item.title)
    );
    let _ = writeln!(
        xml,
        "\t\t<link rel=\"alternate\" type=\"text/html\" href=\"{}\" />\n",
        text(&item.link)
    );
    let _ = writeln!(xml, "\t\t<id>{}</id>", text(&item.guid));
    let _ = writeln!(xml, "\t\t<updated>{}</updated>", text(&item.updated));
    let _ = writeln!(xml, "\t\t<published>{}</published>", text(&item.published));
    for category in &item.categories {
        let _ = writeln!(
            xml,
            "\t\t<category scheme=\"{}\" term=\"{}\" />",
            text(&channel.link),
            text(category)
        );
    }
    let _ = writeln!(
        xml,
        "\n\t\t<summary type=\"html\">{}</summary>\n",
        cdata(&item.description)
    );
    if let Some(content) = &item.content {
        let content = if content.is_empty() {
            &item.description
        } else {
            content
        };
        let _ = writeln!(
            xml,
            "\t\t<content type=\"html\" xml:base=\"{}\">{}</content>\n",
            text(&item.link),
            cdata(content)
        );
    }
    xml.push_str("\t</entry>\n");
}

/// The RDF (RSS 1.0) document (`feed-rdf.php`).
pub(super) fn rdf(channel: &Channel, items: &[Item]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    xml.push_str(
        "\n<rdf:RDF\n\
         \txmlns=\"http://purl.org/rss/1.0/\"\n\
         \txmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"\n\
         \txmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n\
         \txmlns:sy=\"http://purl.org/rss/1.0/modules/syndication/\"\n\
         \txmlns:admin=\"http://webns.net/mvcb/\"\n\
         \txmlns:content=\"http://purl.org/rss/1.0/modules/content/\"\n\
         >\n",
    );
    let _ = writeln!(xml, "<channel rdf:about=\"{}\">", text(&channel.link));
    let _ = writeln!(xml, "\t<title>{}</title>", text(&channel.title));
    let _ = writeln!(xml, "\t<link>{}</link>", text(&channel.link));
    let _ = writeln!(
        xml,
        "\t<description>{}</description>",
        text(&channel.description)
    );
    let _ = writeln!(xml, "\t<dc:date>{}\t</dc:date>", text(&channel.updated));
    xml.push_str(
        "\t<sy:updatePeriod>\n\thourly\n\t</sy:updatePeriod>\n\
         \t<sy:updateFrequency>\n\t1\n\t</sy:updateFrequency>\n\
         \t<sy:updateBase>2000-01-01T12:00+00:00</sy:updateBase>\n\
         \t<items>\n\t\t<rdf:Seq>\n",
    );
    for item in items {
        let _ = writeln!(xml, "\t\t\t<rdf:li rdf:resource=\"{}\"/>", text(&item.link));
    }
    xml.push_str("\t\t</rdf:Seq>\n\t</items>\n</channel>\n");
    for item in items {
        let _ = writeln!(xml, "<item rdf:about=\"{}\">", text(&item.link));
        let _ = writeln!(xml, "\t<title>{}</title>", text(&item.title));
        let _ = writeln!(xml, "\t<link>{}</link>\n", text(&item.link));
        let _ = writeln!(xml, "\t<dc:creator>{}</dc:creator>", cdata(&item.creator));
        let _ = writeln!(xml, "\t<dc:date>{}</dc:date>", text(&item.published));
        for category in &item.categories {
            let _ = writeln!(xml, "\t\t<dc:subject>{}</dc:subject>", cdata(category));
        }
        let _ = writeln!(
            xml,
            "\n\t<description>{}</description>",
            cdata(&item.description)
        );
        if let Some(content) = &item.content {
            let content = if content.is_empty() {
                &item.description
            } else {
                content
            };
            let _ = writeln!(
                xml,
                "\t<content:encoded>{}</content:encoded>",
                cdata(content)
            );
        }
        xml.push_str("</item>\n");
    }
    xml.push_str("</rdf:RDF>\n");
    xml
}

/// The RSS 0.92 document (`feed-rss.php`).
pub(super) fn rss092(channel: &Channel, items: &[Item]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"0.92\">\n<channel>\n",
    );
    let _ = writeln!(xml, "\t<title>{}</title>", text(&channel.title));
    let _ = writeln!(xml, "\t<link>{}</link>", text(&channel.link));
    let _ = writeln!(
        xml,
        "\t<description>{}</description>",
        text(&channel.description)
    );
    let _ = writeln!(
        xml,
        "\t<lastBuildDate>{}</lastBuildDate>",
        text(&channel.build_date)
    );
    xml.push_str("\t<docs>http://backend.userland.com/rss092</docs>\n");
    if let Some(language) = &channel.language {
        let _ = writeln!(xml, "\t<language>{}</language>", text(language));
    }
    xml.push('\n');
    for item in items {
        xml.push_str("\t<item>\n");
        let _ = writeln!(xml, "\t\t<title>{}</title>", text(&item.title));
        let _ = writeln!(
            xml,
            "\t\t<description>{}</description>",
            cdata(&item.description)
        );
        let _ = writeln!(xml, "\t\t<link>{}</link>", text(&item.link));
        xml.push_str("\t</item>\n");
    }
    xml.push_str("</channel>\n</rss>\n");
    xml
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel() -> Channel {
        Channel {
            title: "A & B".to_owned(),
            self_link: "https://example.test/feed/?x=1&y=2".to_owned(),
            link: "https://example.test".to_owned(),
            description: String::new(),
            build_date: "Sat, 28 Nov 2026 10:00:00 +0000".to_owned(),
            language: Some("en-US".to_owned()),
            updated: "2026-11-28T10:00:00Z".to_owned(),
            atom_url: "https://example.test/feed/atom/".to_owned(),
        }
    }

    #[test]
    fn the_channel_escapes_text_and_attributes() {
        let xml = rss2(&channel(), &[], false);
        assert!(xml.contains("<title>A &amp; B</title>"), "{xml}");
        assert!(
            xml.contains("href=\"https://example.test/feed/?x=1&amp;y=2\""),
            "{xml}"
        );
        assert!(xml.contains("<language>en-US</language>"), "{xml}");
        assert!(xml.ends_with("</channel>\n</rss>\n"), "{xml}");
    }

    #[test]
    fn content_cannot_end_its_cdata_section() {
        let item = Item {
            title: "T".to_owned(),
            link: "https://example.test/t/".to_owned(),
            creator: "Jo".to_owned(),
            pub_date: "Sat, 28 Nov 2026 10:00:00 +0000".to_owned(),
            categories: vec!["News".to_owned()],
            guid: "https://example.test/?p=1".to_owned(),
            description: "short".to_owned(),
            content: Some("a ]]> b".to_owned()),
            published: "2026-11-28T10:00:00Z".to_owned(),
            updated: "2026-11-28T10:00:00Z".to_owned(),
        };
        let xml = rss2(&channel(), &[item], false);
        assert!(xml.contains("<![CDATA[a ]]&gt; b]]>"), "{xml}");
        assert!(
            xml.contains("<category><![CDATA[News]]></category>"),
            "{xml}"
        );
    }

    fn item() -> Item {
        Item {
            title: "T & U".to_owned(),
            link: "https://example.test/t/".to_owned(),
            creator: "Jo".to_owned(),
            pub_date: "Sat, 28 Nov 2026 10:00:00 +0000".to_owned(),
            categories: vec!["News".to_owned()],
            guid: "https://example.test/?p=1".to_owned(),
            description: "short".to_owned(),
            content: Some("<p>long</p>".to_owned()),
            published: "2026-11-28T10:00:00Z".to_owned(),
            updated: "2026-11-28T11:00:00Z".to_owned(),
        }
    }

    #[test]
    fn atom_has_the_feed_and_its_entries() {
        let xml = atom(&channel(), &[item()], false);
        assert!(
            xml.contains("xmlns=\"http://www.w3.org/2005/Atom\""),
            "{xml}"
        );
        assert!(xml.contains("<id>https://example.test/feed/atom/</id>"));
        assert!(xml.contains("<updated>2026-11-28T10:00:00Z</updated>"));
        assert!(
            xml.contains("<entry>") && xml.contains("<published>2026-11-28T10:00:00Z</published>")
        );
        assert!(xml.contains("<category scheme=\"https://example.test\" term=\"News\" />"));
        assert!(xml.contains("<content type=\"html\" xml:base=\"https://example.test/t/\"><![CDATA[<p>long</p>]]></content>"));
        let excerpt = Item {
            content: None,
            ..item()
        };
        assert!(!atom(&channel(), &[excerpt], false).contains("<content"));
        assert!(!atom(&channel(), &[item()], true).contains("<entry>"));
    }

    #[test]
    fn rdf_lists_its_items_twice() {
        let xml = rdf(&channel(), &[item()]);
        assert!(
            xml.contains("<rdf:li rdf:resource=\"https://example.test/t/\"/>"),
            "{xml}"
        );
        assert!(xml.contains("<item rdf:about=\"https://example.test/t/\">"));
        assert!(xml.contains("<dc:subject><![CDATA[News]]></dc:subject>"));
        assert!(xml.contains("<content:encoded><![CDATA[<p>long</p>]]></content:encoded>"));
    }

    #[test]
    fn rss092_is_the_small_format() {
        let xml = rss092(&channel(), &[item()]);
        assert!(xml.contains("<rss version=\"0.92\">"), "{xml}");
        assert!(xml.contains("<docs>http://backend.userland.com/rss092</docs>"));
        assert!(xml.contains("<description><![CDATA[short]]></description>"));
        assert!(!xml.contains("content:encoded"));
    }
}
