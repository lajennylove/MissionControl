# 8. Custom post types, taxonomies and custom fields

How to register post types, taxonomies and field groups (in the admin, in Rust code, or from a plugin), the field kinds, and how field values are stored. Behaviour follows WordPress (`register_post_type`, `register_taxonomy`) and ACF 6 (the manager screens and the field model); the developer API follows Poet and ACF Composer (builders that fill labels and keys).

## One definition format

`mission_control_core::types` holds one definition format (`PostTypeDef`, `TaxonomyDef`, `FieldGroupDef`) that the admin's manager screens, Rust code and plugins all produce. `Registry` holds the definitions in use: those made in code and by plugins in memory (`Origin::Code`, `Origin::Plugin`), the admin's in the database (`Origin::Admin`).

| Where a definition comes from | Behaviour |
| --- | --- |
| Admin manager | Stored as a row (table `post_types`, `taxonomies`, `field_groups`; locations in `field_group_locations`), editable. |
| Rust code (`types::code`) | Marked "Defined in code"; the manager shows it locked (read-only editor, no Save, no Delete; the server refuses a save with `DefinitionError::Locked`). |
| Plugin | "Plugin: name"; locked the same way; removed when the plugin is deactivated, and the stored copy (if any) returns. |

**Code wins** (ACF's local JSON rule): a code or plugin definition with the same key replaces the stored one in use. The stored copy stays, shows as "Overridden by code", may be deleted, and may not be saved.

Deleting a definition removes the definition only. Posts, terms and meta stay, as in WordPress and ACF.

Source: `crates/mission-control-core/src/types/{mod,definition,registry,code}.rs`; `docs/cpt-field-manager-design.md` (section 3).

## The Post Types manager (`/mc-admin/post-types`)

ACF 6's Post Types list and editor over `register_post_type`'s options. Needs `manage_options`.

- **List:** plural label, key, taxonomies, number of posts, origin. `post`, `page` and types from code or plugins are listed locked.
- **Editor:** plural and singular labels, the key, taxonomies, Public, Has Archive, Hierarchical; tabs General (supports, description), Visibility (show in menu, menu position, menu icon), Permissions (capability type), REST API (`show_in_rest`). Labels WordPress derives from the two names are left unset, so WordPress's defaults apply.
- **Key:** follows the singular label until edited; **locked after the first save** (the owner's rule); `sanitize_key` rules: at most 20 lowercase letters, digits, `_`, `-`; not a reserved name (`post`, `page`, `attachment`, `revision`, `nav_menu_item`, `custom_css`, `customize_changeset`, `oembed_cache`, `user_request`, the `mc_*` block-theme types, `action`, `author`, `order`, `theme`, the admin page keys) and not a type in use.
- **No supports ticked** is WordPress's default: title and editor.
- **A save** stores the definition, grants the type's capabilities to Administrator, and registers the screens again: the type appears under Content on the next page load, with its REST route (when `show_in_rest`). A deleted type's REST route stays in discovery until restart (the REST registry has no unregister).

Source: `admin/managers/post_types.rs`, `types/definition.rs` (`RESERVED_POST_TYPES`).

## Taxonomy registration

The Taxonomies manager (`/mc-admin/taxonomies`) is ACF 6's: plural and singular labels, the key, the post types it attaches to, Public, Hierarchical; tabs General, Visibility (the admin column) and REST API. The key follows the singular label, locks after the first save, and must be `sanitize_key`'s (at most 32 characters) and not reserved (`category`, `post_tag`, `nav_menu`, `link_category`, `post_format`, `mc_theme`, `mc_template_part_area`, `mc_pattern_category`, the admin page keys). A save registers the term screen under Posts and the taxonomy's box on each attached type's form.

The term links of a custom taxonomy are `/{base}/{term}/` with the base the taxonomy's `rewrite.slug` or its name (see [Permalinks](09-permalinks-and-feeds.md)). The REST route is `/mc-json/mc/v2/{rest_base}` (see [REST API](06-rest-api.md)).

In code, the builders in `types::code` (import from there, not from `types`) make the same definitions as the admin:

```rust
use mission_control_core::types::code::{Field, FieldGroup, PostType};
use mission_control_core::types::{LocationOperator, LocationParam, Support};

let event = PostType::new("event")
    .public(true)
    .show_in_rest(true)
    .menu_icon("dashicons-calendar")
    .support(Support::Thumbnail)
    .field_group("group_event")
    .build()
    .unwrap();
// Register with Registry::register(...)
```

`build` marks the definition `Origin::Code` and validates it, refusing exactly what a JSON definition is refused for. Labels come from the name when unset (Poet's rule: `case_study` gives "Case Studies" and "Case Study"; the plural adds `s`, `es` after `s x z ch sh`, `ies` after a consonant plus `y`). Keys come from names when unset (ACF Composer's rule: the group `event` is `group_event`, its field `venue` is `field_event_venue`, a repeater sub-field `field_event_speakers_name`). Generated keys can collide or be too long (`DefinitionError::GeneratedKey`); set the key with `.key()`.

A plugin with the `register-types` permission registers a type, taxonomy or field group from its `init` (JSON definitions, at most 256 in total), and may not take a slug or key the site's code or another plugin registered.

Source: `admin/managers/taxonomies.rs`, `types/code.rs`, `plugins/host.rs`, `types/definition.rs` (`RESERVED_TAXONOMIES`).

## The Field Group manager (`/mc-admin/field-groups`)

ACF 6's Field Groups list and one-page editor. Needs `manage_options`.

- **List:** title, key, location summary (for example "Post Type is Book or Page Template is wide"), number of fields, origin.
- **Fields:** a repeater of field rows: label, name, type, key (made on first save as `field_` plus 13 hexadecimal digits, as ACF's `uniqid`), Required, default value, instructions, the choices of a select, checkbox or radio (`value : label` per line), placeholder. Rows are added, removed and moved.
- **Settings tabs:** Location Rules ("Show this field group if": rule groups joined by "or", each a repeater of rules joined by "and"; parameter, operator `is equal to` / `is not equal to`, value), Presentation (position, order, hide on screen), Group Settings (description).
- A field's other ACF settings (an import's `return_format`, `wrapper`, ...) are kept by its key.

### Location parameters the editor offers

`Post Type`, `Page Template`, `Post Template`, `Taxonomy`, `User Role`, `Current User Role`. The options page is phase 2: no options page exists.

### Field kinds

The manager offers 22 kinds (ACF names): `text`, `textarea`, `number`, `email`, `url`, `password`, `select`, `checkbox`, `radio`, `true_false`, `date_picker`, `date_time_picker`, `color_picker`, `image`, `file`, `link`, `wysiwyg`, `post_object`, `relationship`, `taxonomy`, `user`, `repeater`.

The definition format (`FIELD_TYPES`, used by code, JSON import and plugins) also takes `group`, `flexible_content`, `gallery` and `clone`: 26 in all. ACF's `checkbox` (several choices) is Ignite's `CheckboxList`; Ignite's `Checkbox` is a yes/no value (ACF's `true_false`). The `password` kind stores a hash and is not readable through `get_field` (decision Q6).

**Repeater, one level.** In the manager, a Repeater row has its own list of Sub Fields, rows of the same settings for every type **except a Repeater**: one level, so the row is a fixed shape for Ignite's repeater (a repeater in a repeater is refused with its message). The definition format allows nesting to `MAX_FIELD_DEPTH` (10) in code; the admin form is one level.

Limits: `MAX_FIELDS`, `MAX_LAYOUTS`, `MAX_CHOICES`, `MAX_KEY_LEN`, `MAX_LOCATION_RULES`, `MAX_JSON_BYTES` bound a definition (each refused with an error that names the limit).

Source: `admin/managers/field_groups.rs`, `types/definition.rs` (`FIELD_TYPES`, limits).

### Reading a value

`get_field::<T>(db, registry, owner, name)` (`types::get_field`) reads the meta by name, else the default of the first top-level field with that name in any group (sorted by `menu_order`, title, key), and decodes it to `T`. It works for posts only; it does not read the `_name` reference, does not format, and has no `the_field`.

Source: `types/field_value.rs`; `docs/acf-parity-review.md` (2.4).

## Storage model

### Today

| Item | Storage |
| --- | --- |
| Definitions | One table per kind: `post_types`, `taxonomies`, `field_groups`, plus `field_group_locations` (one row per rule). Each row holds the definition's JSON. |
| A field value (posts) | Post meta: the value under the field's `name` and `_name` holding the field key, as ACF writes them. Values are JSON text. Never a column. |
| Types | As ACF stores them where JSON allows: text as text, number as number, `true_false` as boolean, dates as `Ymd`, image, file, post, user and term as an integer id, link, relationship, gallery and checkbox list as JSON. |
| **Repeater, group, flexible content** | **JSON in one meta row** under the field name: a list of row objects (repeater) or one object (group). No row-count row, no `name_0_sub` rows, no per-sub-field reference rows. |
| Users, terms, options | The `user_meta`, `term_meta` and `options` tables exist, but **no field-group save path** writes them: only post screens render and save field groups (`ScreenContext::post(slug)` is the only context the code builds). |

### Planned (a change that is decided but not built)

The owner decided (acf-parity-review, Q1) that repeaters will be stored **as ACF does**: a row count plus `name_i_sub` and `_name_i_sub` rows. Existing JSON repeater values will need a one-time migration to that layout. Group and flexible content follow. This is planned (task MC-T09, status PLANNED); **today's storage is the JSON repeater above**. Other recorded decisions: the Book single uses named fields prepared in Rust (Q3); `password` keeps the hash (Q6). Q2 (formatted values by default), Q4, Q5, Q7 (nested repeaters), Q8 and Q9 are not decided.

Source: `docs/acf-parity-review.md` (sections 2.4, 2.5, 7), `docs/agent-ledger.md` (MC-T09).

## Known gaps in this area

See also [Known gaps](13-known-gaps.md). From `docs/cpt-field-manager-design.md` section 6 (written before later work; each item was checked against the code where marked):

| Id | Gap | Check at `acfb496` |
| --- | --- | --- |
| M1 | `checkbox` refused by `FIELD_TYPES` | Resolved: `FIELD_TYPES` now contains `checkbox` (doc is stale). |
| M3 | Position, hide-on-screen and conditional logic are stored and ignored; page template and post template rules never match | Partly resolved. Position is honoured (`resource.rs` places groups after the title, in the main column or the sidebar). Page template, post template, status and user role rules cannot match (only `ScreenContext::post(slug)` is built), and `hide_on_screen` is not on the form (module docs of `types/resource.rs`). Conditional logic: not verified. |
| M4 | Term and user screens render no field groups | Confirmed: only post screens build a field-group context. |
| M5 | Custom taxonomies have no term screens | Resolved: the Taxonomies manager registers the term screen under Posts. |
| M6 | `PostTypeDef` and `TaxonomyDef` have no `active` flag | Confirmed: only `FieldGroupDef` has `active`. |
| M8 | The Menus screen and REST discovery are not updated for a new or deleted type until restart | Confirmed in `admin.rs` (module docs) and `docs/mc-t13-rest-sweep.md`. |
