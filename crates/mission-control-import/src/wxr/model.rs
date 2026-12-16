//! The WXR 1.2 document as Rust values. Text is kept as read; WordPress types are not converted
//! here (that is the mapping's job, section 3 of the plan).

/// A whole export.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Wxr {
    pub channel: Channel,
    pub authors: Vec<Author>,
    pub categories: Vec<Category>,
    pub tags: Vec<Tag>,
    pub terms: Vec<Term>,
    pub items: Vec<Item>,
}

/// The `<channel>` header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Channel {
    pub title: String,
    pub description: String,
    pub base_site_url: String,
    pub base_blog_url: String,
}

/// A `wp:author`. WXR has no password and no role.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Author {
    /// `wp:author_id`: the WordPress user ID, the key of the import ledger.
    pub author_id: i64,
    pub login: String,
    pub email: String,
    pub display_name: String,
    pub first_name: String,
    pub last_name: String,
}

/// A `wp:category`, a hierarchical term. `parent` is the parent's slug, empty at the top.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Category {
    pub term_id: i64,
    pub nicename: String,
    pub parent: String,
    pub name: String,
    pub description: String,
    pub meta: Vec<Meta>,
}

/// A `wp:tag`, a flat term.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tag {
    pub term_id: i64,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub meta: Vec<Meta>,
}

/// A `wp:term`, a term of any taxonomy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Term {
    pub term_id: i64,
    pub taxonomy: String,
    pub slug: String,
    pub parent: String,
    pub name: String,
    pub description: String,
    pub meta: Vec<Meta>,
}

/// A meta row: `wp:postmeta`, `wp:termmeta`. The value is the serialised text as exported.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Meta {
    pub key: String,
    pub value: String,
}

/// An `<item>`: a post, page, attachment or custom type item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    pub title: String,
    pub link: String,
    pub guid: String,
    /// `dc:creator`: the author's login.
    pub creator: String,
    pub content: String,
    pub excerpt: String,
    pub post_id: i64,
    pub post_date: String,
    pub post_date_gmt: String,
    pub post_modified: String,
    pub post_modified_gmt: String,
    pub comment_status: String,
    pub ping_status: String,
    pub post_name: String,
    pub status: String,
    pub post_parent: i64,
    pub menu_order: i64,
    pub post_type: String,
    pub post_password: String,
    pub is_sticky: bool,
    /// Set on attachments only.
    pub attachment_url: String,
    /// The `<category domain=".." nicename="..">` elements.
    pub terms: Vec<ItemTerm>,
    pub meta: Vec<Meta>,
    /// Comments are counted, not read: Mission Control has none yet.
    pub comment_count: usize,
}

/// A term the item is filed under.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemTerm {
    pub domain: String,
    pub nicename: String,
    pub name: String,
}
