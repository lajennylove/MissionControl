//! RSS 2.0 feeds, written as WordPress's `feed-rss2.php` and `feed-rss2-comments.php` write
//! them: the channel's title, links, description, build date, language and syndication hints,
//! then one `item` per post with its title, link, creator, `pubDate`, categories, `guid`,
//! description and `content:encoded`.
//!
//! This module only writes the XML from values the front end has read; the routing decides what
//! the feed is of (see [`Resolved::Feed`](super::Resolved::Feed)).

use std::fmt::Write;

use crate::text::escape_html;

/// The `Content-Type` of an RSS 2.0 feed (`feed_content_type( 'rss2' )` and the blog charset).
pub const RSS2_CONTENT_TYPE: &str = "application/rss+xml; charset=UTF-8";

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
    /// The filtered content; empty for a protected post, whose excerpt stands in.
    pub content: String,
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
    let content = if item.content.is_empty() {
        &item.description
    } else {
        &item.content
    };
    let _ = writeln!(
        xml,
        "\t\t<content:encoded>{}</content:encoded>",
        cdata(content)
    );
    xml.push_str("\t</item>\n");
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
            content: "a ]]> b".to_owned(),
        };
        let xml = rss2(&channel(), &[item], false);
        assert!(xml.contains("<![CDATA[a ]]&gt; b]]>"), "{xml}");
        assert!(
            xml.contains("<category><![CDATA[News]]></category>"),
            "{xml}"
        );
    }
}
