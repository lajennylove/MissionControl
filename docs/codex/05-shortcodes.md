# 5. Shortcodes

WordPress's `[tag attr="value"]content[/tag]` syntax inside post content, and the one shortcode Mission Control registers. User-facing syntax is WordPress's; the registry is a Rust type (like the hook registry) rather than a global function.

## The shortcode API

`mission_control_core::content::Shortcodes` is a registry. Methods take `&self`; the registry may change while the site serves, and callbacks never run under its lock, so a callback may itself call `do_shortcodes` or register shortcodes.

| Method | WordPress | Notes |
| --- | --- | --- |
| `Shortcodes::new()` | | An empty registry. |
| `add_shortcode(tag, owner, callback) -> Result<(), InvalidShortcodeTag>` | `add_shortcode` | The callback is `Fn(&Attributes, Option<&str>) -> String`. Registering a tag again replaces its callback and owner. A tag is refused when it is empty or contains whitespace, a control character, or any of `& / < > [ ] =`. |
| `remove_shortcode(tag) -> bool` | `remove_shortcode` | |
| `shortcode_exists(tag) -> bool` | `shortcode_exists` | |
| `remove_owner(&Owner)` | | Removes every shortcode a plugin or theme registered (on deactivation). |
| `do_shortcodes(content) -> String` | `do_shortcode` | Replaces each registered shortcode with its callback's output. Unknown tags and malformed brackets stay as text. |
| `register_the_content(&Arc<Self>, &Hooks)` | the default `the_content` filters | Adds `wpautop` and `shortcode_unautop` at priority 10 and `do_shortcodes` at 11 on the typed `the_content` filter, owned by `Owner::Core`. Content with block markup (`<!-- wp:`) is left alone by `wpautop`. |
| `register_core_shortcodes(&Arc<Self>)` | | Registers `[caption]`. The app calls it at start. |

`Attributes` (the callback's first argument) follows `shortcode_parse_atts`:

| Method | Returns |
| --- | --- |
| `Attributes::parse(text)` | Parses the text between the tag name and `]`. |
| `get(name)` | A named attribute (`name="v"`, `name='v'` or `name=v`; names are lowercased). |
| `positional(index)`, `positionals()` | Unnamed words or quoted strings, in source order. |
| `named()` | Named attributes in source order. |
| `is_empty()` | |

Example:

```rust
let shortcodes = Shortcodes::new();
shortcodes
    .add_shortcode("shout", Owner::Core, |atts, content| {
        let end = atts.get("end").unwrap_or("!");
        format!("{}{end}", content.unwrap_or("").to_uppercase())
    })
    .unwrap();
assert_eq!(shortcodes.do_shortcodes("[shout end='?']hi[/shout]"), "HI?");
assert_eq!(shortcodes.do_shortcodes("[[shout]]"), "[shout]");
```

### Grammar (WordPress's `get_shortcode_regex`, scanned by hand)

- `[tag]` and `[tag /]` are self-closing; `[tag]...[/tag]` encloses content, up to the first `[/tag]`. With no closing tag the content is `None`.
- `[[tag]]` is an escape: it prints `[tag]` literally, enclosed content and closing tag included. A half escape (`[[tag]` or `[tag]]`) keeps the stray bracket around the output.
- A tag that is not registered is left as text.
- A tag name ends at the first character that is not a word character or `-`, so `[gallery2]` is not `[gallery]`.
- Nested shortcodes in enclosed content are **not** processed automatically (as in WordPress): the callback decides, usually by calling `do_shortcodes` on its content.
- A callback's `String` is inserted as is. Nothing is escaped: a callback must escape any attribute value it prints.
- A shortcode inside an HTML tag's quoted attribute value runs, and its output is kept only when kses allows the attribute; every other bracket inside a tag is left as written.

Source: `crates/mission-control-core/src/content/shortcode.rs`.

## `[caption]`

`[caption]` is the only shortcode registered by default. It was `mc_caption` for a time and was renamed to WordPress's name `caption` (MC-T28; the `wp_caption` alias was removed with it). Because it is **content syntax**, which the editor writes and imported WordPress posts already contain, it keeps WordPress's name; this is a decision of the owner. A post that contains `[wp_caption]` or `[mc_caption]` does not render as a caption.

The editor's Add Media inserts it for an image with a caption:

```text
[caption id="attachment_7" align="aligncenter" width="300"]<img ... /> A caption[/caption]
```

It renders WordPress 6's HTML5 output:

```html
<figure id="attachment_7" aria-describedby="caption-attachment-7" style="width: 300px"
    class="wp-caption aligncenter"><img ... /><figcaption id="caption-attachment-7"
    class="wp-caption-text">A caption</figcaption></figure>
```

Behaviour, as WordPress's `img_caption_shortcode` (Ruling R134):

- The caption is the `caption` attribute, or, in the new style, the text after the image (and the link around it) in the content, trimmed; anything before the image is dropped.
- With no width (not a whole number of at least 1) or no caption, the content is returned without the wrapper.
- `id` and `caption_id` are cleaned as `sanitize_html_class` cleans them; `caption_id` defaults to `caption-` plus the id with `_` written `-`. Every attribute printed is escaped.
- The content runs through the shortcodes again.
- The caption is printed as stored, HTML included. WordPress runs `wp_kses` on a `caption` attribute that holds `<`; Mission Control prints that attribute with its tags stripped instead (a kses pass at render time is not available).

Source: `crates/mission-control-core/src/content/caption.rs`, `tests/shortcode.rs`; `docs/mc-t28-names.md`, `docs/mc-t27-merge.md`.

## What is not built

No other shortcode is registered (no `[gallery]`, `[embed]`, ...): a search of the source for `add_shortcode(` and `register_core_shortcodes` finds only `[caption]`. The manifest declares a `shortcodes` permission, but the host links only five interfaces (`INTERFACES`: `logging`, `hooks`, `content-read`, `content-write`, `types`), so a WASM plugin has no way to register a shortcode at `acfb496` (the same holds for the `admin-pages`, `rest-routes`, `http` and `data-files` permissions).
