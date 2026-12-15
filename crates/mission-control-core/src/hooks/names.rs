//! The names of the `mc_*` hooks Mission Control fires, as constants, with the WordPress hook
//! each one replaces and the payload type it is fired with. Use the constant, not the string:
//! a typo is then a compile error.
//!
//! Naming rule: WordPress's name with the `mc_` prefix (`wp_head` is `mc_head`, as `wp_` is the
//! prefix WordPress gives its own functions and `mc_` is ours). The plugin's own hooks keep their
//! name under the prefix (`seopress_titles_title` becomes `mc_seo_titles_title`, fired by the SEO
//! code).
//!
//! | Constant | WordPress | Kind | Payload (action) or value and args (filter) |
//! | --- | --- | --- | --- |
//! | [`MC_HEAD`] | `wp_head` | action | [`HeadArgs`](crate::front::HeadArgs) |
//! | [`MC_FOOTER`] | `wp_footer` | action | [`HeadArgs`](crate::front::HeadArgs) |
//! | [`MC_BODY_OPEN`] | `wp_body_open` | action | [`HeadArgs`](crate::front::HeadArgs) |
//! | [`MC_BODY_CLASS`] | `body_class` | filter | `Vec<String>`, [`PageInfo`](crate::front::PageInfo) |
//! | [`MC_POST_CLASS`] | `post_class` | filter | `Vec<String>`, `i64` (the post id) |
//! | [`MC_PRE_DOCUMENT_TITLE`] | `pre_get_document_title` | filter | `String` (empty), [`PageInfo`](crate::front::PageInfo) |
//! | [`MC_DOCUMENT_TITLE_SEPARATOR`] | `document_title_separator` | filter | `String`, [`PageInfo`](crate::front::PageInfo) |
//! | [`MC_DOCUMENT_TITLE_PARTS`] | `document_title_parts` | filter | [`TitleParts`](crate::front::TitleParts), [`PageInfo`](crate::front::PageInfo) |
//! | [`MC_DOCUMENT_TITLE`] | `document_title` | filter | `String`, [`PageInfo`](crate::front::PageInfo) |
//! | [`MC_GET_TITLE_RSS`] | `get_wp_title_rss` | filter | `String`, [`PageInfo`](crate::front::PageInfo) |
//! | [`MC_TITLE_RSS`] | `wp_title_rss` | filter | `String`, [`PageInfo`](crate::front::PageInfo) |
//! | [`MC_THE_TITLE`] | `the_title` | filter | `String`, `i64` (the post id) |
//! | [`MC_THE_CONTENT`] | `the_content` | filter | `String`, `i64` (the post id) |
//! | [`MC_THE_EXCERPT`] | `the_excerpt` | filter | `String`, `i64` (the post id) |
//! | [`MC_ROBOTS`] | `wp_robots` | filter | `Vec<String>`, [`PageInfo`](crate::front::PageInfo) |
//! | [`MC_TEMPLATE_REDIRECT`] | `template_redirect` | action | [`TemplateRedirect`](crate::front::TemplateRedirect) |
//! | [`MC_ADMIN_INIT`] | `admin_init` | action | [`AdminInit`](super::admin::AdminInit) |
//! | [`MC_ADMIN_MENU`] | `admin_menu` | action | [`AdminMenu`](super::admin::AdminMenu) |
//! | [`MC_ADD_META_BOXES`] | `add_meta_boxes` | action | [`MetaBoxes`](super::admin::MetaBoxes) |
//! | [`MC_SAVE_POST`] | `save_post` | action | [`SavePost`](super::payloads::SavePost) |
//! | [`MC_REST_API_INIT`] | `rest_api_init` | action | [`RestApiInit`](super::payloads::RestApiInit) |
//! | [`MC_USER_REGISTER`] | `user_register` | action | [`UserRegister`](super::payloads::UserRegister) |
//! | [`MC_PROFILE_UPDATE`] | `profile_update` | action | [`ProfileUpdate`](super::payloads::ProfileUpdate) |
//! | [`MC_ACF_LOAD_VALUE`] | `acf/load_value` | filter | `Value`, [`FieldFilterArgs`](super::payloads::FieldFilterArgs) |
//! | [`MC_ACF_FORMAT_VALUE`] | `acf/format_value` | filter | `Value`, [`FieldFilterArgs`](super::payloads::FieldFilterArgs) |
//! | [`MC_ACF_UPDATE_VALUE`] | `acf/update_value` | filter | `Value`, [`FieldFilterArgs`](super::payloads::FieldFilterArgs) |

/// `wp_head`: prints into the `<head>` (priority 1 robots, 8 styles and scripts, 10 the rest).
pub const MC_HEAD: &str = "mc_head";
/// `wp_footer`: prints before `</body>`.
pub const MC_FOOTER: &str = "mc_footer";
/// `wp_body_open`: prints right after `<body>`.
pub const MC_BODY_OPEN: &str = "mc_body_open";
/// `body_class`: the classes of `<body>`.
pub const MC_BODY_CLASS: &str = "mc_body_class";
/// `post_class`: the classes of one post.
pub const MC_POST_CLASS: &str = "mc_post_class";
/// `acf/load_value` (ACF's name, under the `mc_` rule): a field's value as it is read from its
/// location, before it is formatted. The value, [`FieldFilterArgs`](super::payloads::FieldFilterArgs).
pub const MC_ACF_LOAD_VALUE: &str = "mc_acf_load_value";
/// `acf/format_value`: a field's value after its format (`get_field`'s default). The value,
/// [`FieldFilterArgs`](super::payloads::FieldFilterArgs).
pub const MC_ACF_FORMAT_VALUE: &str = "mc_acf_format_value";
/// `acf/update_value`: a value before it is saved to its location (`update_field`). The value,
/// [`FieldFilterArgs`](super::payloads::FieldFilterArgs).
pub const MC_ACF_UPDATE_VALUE: &str = "mc_acf_update_value";
/// `pre_get_document_title`: a non-empty value replaces the whole title.
pub const MC_PRE_DOCUMENT_TITLE: &str = "mc_pre_document_title";
/// `document_title_separator`: the text between the title's parts.
pub const MC_DOCUMENT_TITLE_SEPARATOR: &str = "mc_document_title_separator";
/// `document_title_parts`: the title, page number and site name before they are joined.
pub const MC_DOCUMENT_TITLE_PARTS: &str = "mc_document_title_parts";
/// `document_title`: the finished `<title>` text.
pub const MC_DOCUMENT_TITLE: &str = "mc_document_title";
/// `get_wp_title_rss`: the document title as the feed's title, before `mc_title_rss`.
pub const MC_GET_TITLE_RSS: &str = "mc_get_title_rss";
/// `wp_title_rss`: the feed channel title, as printed.
pub const MC_TITLE_RSS: &str = "mc_title_rss";
/// `the_title`: a post's title on its way to the page.
pub const MC_THE_TITLE: &str = "mc_the_title";
/// `the_content`: a post's body on its way to the page.
pub const MC_THE_CONTENT: &str = "mc_the_content";
/// `the_excerpt`: a post's excerpt on its way to the page.
pub const MC_THE_EXCERPT: &str = "mc_the_excerpt";
/// `wp_robots`: the directives of the robots meta tag.
pub const MC_ROBOTS: &str = "mc_robots";
/// `template_redirect`: before the front-end template is chosen; a callback may redirect.
pub const MC_TEMPLATE_REDIRECT: &str = "mc_template_redirect";
/// `admin_init`: on each admin request.
pub const MC_ADMIN_INIT: &str = "mc_admin_init";
/// `admin_menu`: when the admin menu is built; callbacks add pages.
pub const MC_ADMIN_MENU: &str = "mc_admin_menu";
/// `add_meta_boxes`: when an editor opens; callbacks add boxes of fields.
pub const MC_ADD_META_BOXES: &str = "mc_add_meta_boxes";
/// `save_post`: after a post is saved from the admin or the REST API.
pub const MC_SAVE_POST: &str = "mc_save_post";
/// `rest_api_init`: once, before the first REST request is answered.
pub const MC_REST_API_INIT: &str = "mc_rest_api_init";
/// `user_register`: once after a user is created from the admin's Users screen.
pub const MC_USER_REGISTER: &str = "mc_user_register";
/// `profile_update`: once after a user's profile is saved (the profile page, in either admin
/// theme, or the Users screen's Edit User form).
pub const MC_PROFILE_UPDATE: &str = "mc_profile_update";
