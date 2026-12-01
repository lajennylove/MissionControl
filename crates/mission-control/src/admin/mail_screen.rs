//! The Mail screen of the admin (MC-T49), drawn in the admin chrome: the Ignite resource
//! `mail` (core's `admin::mail`) gives the page at `/mc-admin/mail`, and [`MailViews`] draws the
//! Mail sections into it, before the page's first card. The views are chosen with `?view=`:
//! the main page (settings, secrets, connections, test email, log), `connectivity`,
//! `diagnostics`, `setup` (the step-by-step wizard), `tester` and `health`.
//!
//! The POST routes (settings, test email, tester, OAuth) check the CSRF token and
//! `manage_options`, and redirect back to a view. Nothing shows a secret or a token.

use std::io::Cursor;
use std::sync::Arc;

use ignite_panel::{AdminUser, CsrfToken};
use mission_control_core::admin::managers::MANAGE_OPTIONS;
use mission_control_core::content::{delete_option, get_option, set_option};
use mission_control_core::hooks::Hooks;
use mission_control_core::mail::{MailMessage, mc_send_mail};
use mission_control_core::mail_auth::{self, Check, Verdict};
use mission_control_core::mail_log::{self, Outcome};
use mission_control_core::mail_oauth::{self, Provider};
use mission_control_core::mail_settings;
use mission_control_core::plugins::{
    AuthMechanism, Plugins, SmtpConfig, SmtpEncryption, smtp_probe,
};
use orbit_orm::Database;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::{ContentType, Method, Status};
use rocket::request::{FromRequest, Request};
use rocket::response::Redirect;
use rocket::response::content::RawHtml;
use rocket::{Response, Route, State};
use serde_json::{Value, json};

use super::media::{escape, token_matches};
use super::wordpress_theme::NAME as WORDPRESS;
use super::{ADMIN_PATH, ADMIN_SEGMENT, error_page};

/// The Mail screen's path (the Ignite resource's slug under the admin path).
const MAIL_PATH: &str = "/mail";
/// The card Ignite draws its page in; the Mail sections go before it.
const CARD: &str = "<section class=\"ig-card p-0\">";
/// The option that keeps the last tester result, for its view.
const TESTER_LAST: &str = "MAIL_TESTER_LAST";

fn page_url(query: &str) -> String {
    format!("{ADMIN_PATH}{MAIL_PATH}?{query}")
}

fn forbidden() -> (Status, RawHtml<String>) {
    (
        Status::Forbidden,
        error_page(
            "Error",
            None,
            "Sorry, you are not allowed to change the mail settings on this site.",
        ),
    )
}

fn unavailable(what: &str) -> (Status, RawHtml<String>) {
    (Status::InternalServerError, error_page("Error", None, what))
}

fn expired() -> (Status, RawHtml<String>) {
    (
        Status::new(419),
        error_page("Error", None, "The form has expired. Please try again."),
    )
}

/// Percent-decodes a form field (`+` is a space).
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The fields of an urlencoded body or query, in order.
fn form_fields(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// The site's address, without a trailing slash, from the `siteurl` option.
async fn site_url(db: &Database) -> Option<String> {
    match get_option(db, "siteurl").await {
        Ok(Some(Value::String(url))) if !url.trim().is_empty() => {
            Some(url.trim().trim_end_matches('/').to_owned())
        }
        _ => None,
    }
}

fn provider_or_404(slug: &str) -> Result<Provider, (Status, RawHtml<String>)> {
    mail_oauth::provider(slug).ok_or_else(|| {
        (
            Status::NotFound,
            error_page("Error", None, "There is no such mail connection."),
        )
    })
}

async fn text_option(db: &Database, name: &str) -> Option<String> {
    match get_option(db, name).await {
        Ok(Some(Value::String(v))) if !v.trim().is_empty() => Some(v.trim().to_owned()),
        _ => None,
    }
}

async fn settings_map(db: &Database) -> Vec<(String, String)> {
    mail_settings::load(db).await.unwrap_or_default()
}

fn setting<'a>(values: &'a [(String, String)], name: &str) -> Option<&'a str> {
    values
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Whether an environment variable is set (its value is never read out).
/// The secrets the mailer needs now. SMTP needs its password only with a user name: a server with
/// no login (a relay on the local network) needs none.
fn needed_secrets(mailer: Option<&str>, values: &[(String, String)]) -> &'static [&'static str] {
    match mailer {
        Some("smtp") if setting(values, "MAIL_USERNAME").is_none() => &[],
        Some(m) => mail_settings::secrets_of(m),
        None => &[],
    }
}

/// The secrets the Mail settings screen offers a box for. SMTP's password box is always there, so
/// it is entered with the other settings; the plugin sends it only with a user name (see
/// [`needed_secrets`]).
fn offered_secrets(mailer: Option<&str>) -> &'static [&'static str] {
    match mailer {
        Some("smtp") => &["MAIL_PASSWORD"],
        Some(m) => mail_settings::secrets_of(m),
        None => &[],
    }
}

/// The site secret that seals the saved secrets (read from the environment only for this).
fn site_secret() -> String {
    std::env::var("IGNITE_SECRET_KEY").unwrap_or_default()
}

/// What is saved for each of `names`: set (masked), not set, or unreadable.
async fn secret_states(
    db: &Database,
    names: &[&str],
) -> Vec<(String, mail_settings::SecretStatus)> {
    let secret = site_secret();
    let mut out = Vec::new();
    for name in names {
        let status = mail_settings::secret_status(db, name, &secret)
            .await
            .unwrap_or(mail_settings::SecretStatus::NotSet);
        out.push(((*name).to_owned(), status));
    }
    out
}

/// Whether every secret in `states` is saved and opens.
fn secrets_ready(states: &[(String, mail_settings::SecretStatus)]) -> bool {
    states
        .iter()
        .all(|(_, s)| matches!(s, mail_settings::SecretStatus::Set(_)))
}

const SECTION_NAMES: [(&str, &str); 17] = [
    (
        "MAIL_DKIM_SELECTOR",
        "DKIM selector (for the health report and the tester)",
    ),
    ("MAIL_MAILER", "Mailer (MAIL_MAILER)"),
    ("MAIL_FROM_ADDRESS", "From address"),
    ("MAIL_FROM_NAME", "From name"),
    ("MAIL_HOST", "SMTP host"),
    ("MAIL_PORT", "SMTP port"),
    (
        "MAIL_ENCRYPTION",
        "Encryption (tls = STARTTLS, ssl = TLS from the start, none)",
    ),
    ("MAIL_USERNAME", "SMTP user name"),
    ("MAIL_AUTH", "Authentication (plain or login)"),
    ("MAILGUN_DOMAIN", "Mailgun domain"),
    ("MAILGUN_ENDPOINT", "Mailgun endpoint"),
    ("SENDGRID_REGION", "SendGrid region (us or eu)"),
    ("SPARKPOST_REGION", "SparkPost region (us or eu)"),
    ("GMAIL_CLIENT_ID", "Gmail client id"),
    ("OUTLOOK_CLIENT_ID", "Outlook client id"),
    ("GMAIL_REFRESH_TOKEN", "Gmail connection"),
    ("OUTLOOK_REFRESH_TOKEN", "Outlook connection"),
];

/// The settings the form shows as inputs (the connection tokens are shown as status only).
const FORM_NAMES: [&str; 15] = [
    "MAIL_DKIM_SELECTOR",
    "MAIL_MAILER",
    "MAIL_FROM_ADDRESS",
    "MAIL_FROM_NAME",
    "MAIL_HOST",
    "MAIL_PORT",
    "MAIL_ENCRYPTION",
    "MAIL_USERNAME",
    "MAIL_AUTH",
    "MAILGUN_DOMAIN",
    "MAILGUN_ENDPOINT",
    "SENDGRID_REGION",
    "SPARKPOST_REGION",
    "GMAIL_CLIENT_ID",
    "OUTLOOK_CLIENT_ID",
];

fn label_of(name: &str) -> &'static str {
    SECTION_NAMES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, l)| *l)
        .unwrap_or("")
}

/// The theme the Mail sections are drawn in. The plugins screen draws the same way: Ignite's
/// classes in Ignite, WordPress's (its notices, buttons, form tables and status tabs) in WordPress.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    wordpress: bool,
}

/// How a status reads.
#[derive(Clone, Copy)]
enum Tone {
    Good,
    Bad,
    Muted,
}

/// Both themes: a table wider than the page scrolls in its own box, so a phone's page never
/// scrolls sideways.
const MAIL_STYLE: &str = "<style>.mc-mail .mc-mail-scroll { overflow-x: auto; max-width: 100%; }\
    .mc-mail .mc-mail-cards { display: grid; margin: 0 0 16px; grid-template-columns: minmax(0, 1fr); gap: 16px; align-items: stretch; }\
    .mc-mail .mc-mail-cards > section { margin: 0; display: flex; flex-direction: column; }\
    @media (min-width: 48rem) { .mc-mail .mc-mail-cards { grid-template-columns: repeat(2, minmax(0, 1fr)); } }\
    @media (min-width: 64rem) { .mc-mail .mc-mail-cards { grid-template-columns: repeat(3, minmax(0, 1fr)); } }\
    </style>";

/// The WordPress theme's status colours and spacing, which its layout does not name. Scoped to
/// the Mail page.
const WP_STYLE: &str = "<style>\
    .mc-mail .mc-mail-good { color: #00a32a; font-weight: 600; }\
    .mc-mail .mc-mail-bad { color: #d63638; font-weight: 600; }\
    .mc-mail .mc-mail-muted { color: #646970; }\
    .mc-mail .mc-mail-tabs { float: none; margin: 8px 0 16px; overflow: hidden; }\
    .mc-mail .mc-mail-section { margin: 0 0 24px; }\
    .mc-mail .mc-mail-section h2 { color: #1d2327; font-size: 1.3em; margin: 1em 0 0.3em; }\
    .mc-mail .mc-mail-section h3 { color: #1d2327; font-size: 1.1em; margin: 1.5em 0 0.3em; }\
    .mc-mail .form-table { margin-top: 0.5em; }\
    .mc-mail .form-table th { width: 200px; }\
    .mc-mail .form-table td { padding: 10px; vertical-align: top; }\
    .mc-mail .form-table th { padding: 10px; vertical-align: top; text-align: left; }\
    .mc-mail input:not([type=\"checkbox\"]):not([type=\"radio\"]):not([type=\"submit\"]):not([type=\"hidden\"]), .mc-mail select { box-sizing: border-box; height: 32px; min-height: 32px; margin: 0; padding: 0 8px; font-size: 14px; line-height: 2; }\
    .mc-mail .mc-mail-card { background: #fff; border: 1px solid #c3c4c7; border-radius: 4px; padding: 0.25em 1.25em 1em; margin: 0 0 16px; }\
    .mc-mail .mc-mail-card h3 { color: #1d2327; font-size: 1.1em; margin: 0.9em 0 0.2em; }\
    .mc-mail p.submit { margin: 16px 0 0; padding: 0; }\
    body.wp-admin .mc-mail .button, body.wp-admin .mc-mail a.button, body.wp-admin .mc-mail button { margin-top: 8px; margin-bottom: 8px; }\
    </style>";

impl Look {
    /// The look of the admin theme `user` has chosen.
    pub(crate) fn of(user: &AdminUser) -> Self {
        Self {
            wordpress: user.admin_theme() == WORDPRESS,
        }
    }

    /// A section: its id, its heading, one line on what it is for, and its body.
    fn section(self, id: &str, title: &str, lead: &str, body: &str) -> String {
        let (class, heading, text) = if self.wordpress {
            ("mc-mail-section", "", "description")
        } else {
            (
                "ig-card mb-6",
                " class=\"text-lg font-semibold\"",
                "text-sm",
            )
        };
        format!(
            "<section id=\"{id}\" class=\"{class}\" aria-labelledby=\"{id}-title\">\
             <h2 id=\"{id}-title\"{heading}>{}</h2><p class=\"{text}\">{}</p>{body}</section>",
            escape(title),
            escape(lead)
        )
    }

    /// A section drawn as a card, like the provider cards: its heading, its line, and its body.
    fn card_section(self, id: &str, title: &str, lead: &str, body: &str) -> String {
        let (class, heading, text) = if self.wordpress {
            ("mc-mail-section mc-mail-card", "", "description")
        } else {
            (
                "ig-card mb-6",
                " class=\"text-lg font-semibold\"",
                "text-sm",
            )
        };
        format!(
            "<section id=\"{id}\" class=\"{class}\" aria-labelledby=\"{id}-title\">\
             <h2 id=\"{id}-title\"{heading}>{}</h2><p class=\"{text}\">{}</p>{body}</section>",
            escape(title),
            escape(lead)
        )
    }

    /// A sub-heading inside a section.
    fn sub(self, title: &str) -> String {
        let class = if self.wordpress {
            ""
        } else {
            " class=\"text-sm font-semibold mt-5\""
        };
        format!("<h3{class}>{}</h3>", escape(title))
    }

    /// A line of help or a note.
    fn note(self, text: &str) -> String {
        let class = if self.wordpress {
            "description"
        } else {
            "text-sm"
        };
        format!("<p class=\"{class}\">{}</p>", escape(text))
    }

    /// The class of a button: primary (the main action) or secondary.
    fn button_class(self, primary: bool) -> &'static str {
        match (self.wordpress, primary) {
            (true, true) => "button button-primary",
            (true, false) => "button",
            (false, true) => "ig-btn ig-btn-primary",
            (false, false) => "ig-btn ig-btn-outline",
        }
    }

    /// A submit button.
    fn button(self, label: &str, primary: bool) -> String {
        format!(
            "<button type=\"submit\" class=\"{}\">{}</button>",
            self.button_class(primary),
            escape(label)
        )
    }

    /// A link that looks like a button.
    fn link(self, href: &str, label: &str, primary: bool) -> String {
        format!(
            "<a href=\"{href}\" class=\"{}\">{}</a>",
            self.button_class(primary),
            escape(label)
        )
    }

    /// The row of buttons that ends a form.
    fn actions(self, inner: &str) -> String {
        if self.wordpress {
            format!("<p class=\"submit\">{inner}</p>")
        } else {
            format!("<div class=\"mt-5 flex flex-wrap items-center gap-3\">{inner}</div>")
        }
    }

    /// The class of a text input or a select.
    fn input_class(self) -> &'static str {
        if self.wordpress {
            "regular-text"
        } else {
            "ig-input"
        }
    }

    /// A notice: a success or an error, announced to screen readers.
    fn notice(self, ok: bool, text: &str) -> String {
        if self.wordpress {
            format!(
                "<div class=\"notice notice-{}\" role=\"status\"><p>{}</p></div>",
                if ok { "success" } else { "error" },
                escape(text)
            )
        } else {
            format!(
                "<div class=\"ig-card mb-6 shadow-none {}\" role=\"status\"><p>{}</p></div>",
                if ok {
                    "ig-tone-success"
                } else {
                    "ig-tone-error"
                },
                escape(text)
            )
        }
    }

    /// A status word in its tone. `html` is already escaped or marked up.
    fn tone(self, tone: Tone, html: &str) -> String {
        match (self.wordpress, tone) {
            (true, Tone::Good) => format!("<span class=\"mc-mail-good\">{html}</span>"),
            (true, Tone::Bad) => format!("<span class=\"mc-mail-bad\">{html}</span>"),
            (true, Tone::Muted) => format!("<span class=\"mc-mail-muted\">{html}</span>"),
            (false, Tone::Good) => {
                format!("<span class=\"ig-badge ig-tone-success\">{html}</span>")
            }
            (false, Tone::Bad) => format!("<span class=\"ig-badge ig-tone-error\">{html}</span>"),
            (false, Tone::Muted) => {
                format!("<span class=\"ig-badge ig-tone-secondary\">{html}</span>")
            }
        }
    }

    /// A text input of type `kind`, with `attrs` added (such as `required`).
    fn input(self, kind: &str, id: &str, value: &str, attrs: &str) -> String {
        format!(
            "<input type=\"{kind}\" id=\"{id}\" name=\"{id}\" value=\"{}\" class=\"{}\"{attrs}>",
            escape(value),
            self.input_class()
        )
    }

    /// One labelled control: a row of WordPress's form table, or a stacked field in Ignite.
    fn field(self, id: &str, label: &str, control: &str, help: &str) -> String {
        if self.wordpress {
            let help = if help.is_empty() {
                String::new()
            } else {
                format!("<p class=\"description\">{}</p>", escape(help))
            };
            format!(
                "<tr><th scope=\"row\"><label for=\"{id}\">{}</label></th><td>{control}{help}</td></tr>",
                escape(label)
            )
        } else {
            let help = if help.is_empty() {
                String::new()
            } else {
                format!("<p class=\"text-xs\">{}</p>", escape(help))
            };
            format!(
                "<div class=\"flex flex-col gap-1\"><label class=\"ig-label\" for=\"{id}\">{}</label>{control}{help}</div>",
                escape(label)
            )
        }
    }

    /// The fields of a form, from the rows [`Look::field`] made.
    fn fields(self, rows: &str) -> String {
        if self.wordpress {
            format!(
                "<div class=\"mc-mail-scroll\"><table class=\"form-table\" role=\"presentation\">{rows}</table></div>"
            )
        } else {
            format!("<div class=\"flex flex-col gap-4\">{rows}</div>")
        }
    }

    /// A table with a heading row. `rows` are made by [`row`].
    fn table(self, head: &[&str], rows: &[String]) -> String {
        let class = if self.wordpress {
            "wp-list-table widefat fixed striped"
        } else {
            "ig-table"
        };
        let heads: String = head
            .iter()
            .map(|h| format!("<th>{}</th>", escape(h)))
            .collect();
        // A table wider than a phone scrolls in its own box, never the page (see `MAIL_STYLE`).
        format!(
            "<div class=\"mc-mail-scroll\"><table class=\"{class}\"><thead><tr>{heads}</tr></thead><tbody>{}</tbody></table></div>",
            rows.concat()
        )
    }

    /// The tabs of the page: each item is (address, label, whether it is the current one).
    fn tabs(self, items: &[(String, String, bool)]) -> String {
        let mut html = if self.wordpress {
            String::from("<ul class=\"subsubsub mc-mail-tabs\">")
        } else {
            String::from("<nav class=\"mc-mail-tabs mb-6 flex flex-wrap gap-2\">")
        };
        for (href, label, current) in items {
            let aria = if *current {
                " aria-current=\"page\""
            } else {
                ""
            };
            let link = if self.wordpress {
                let class = if *current {
                    " class=\"ig-tab-active\""
                } else {
                    ""
                };
                format!(
                    "<li><a href=\"{href}\"{class}{aria}>{}</a></li>",
                    escape(label)
                )
            } else {
                format!(
                    "<a href=\"{href}\" class=\"{}\"{aria}>{}</a>",
                    self.button_class(*current),
                    escape(label)
                )
            };
            html.push_str(&link);
        }
        html.push_str(if self.wordpress { "</ul>" } else { "</nav>" });
        html
    }
}

/// One table row of cells, each already escaped or marked up.
fn row(cells: &[String]) -> String {
    let cells: String = cells.iter().map(|c| format!("<td>{c}</td>")).collect();
    format!("<tr>{cells}</tr>")
}

/// The hidden field that carries the form token.
fn hidden_token(token: &str) -> String {
    format!(
        "<input type=\"hidden\" name=\"_token\" value=\"{}\">",
        escape(token)
    )
}

/// The settings form: one input per setting, prefilled, then the secrets and Save.
/// One provider's card: its id, its heading, one line on what it is for, and its body (fields,
/// secrets, a connect link). Every card is in the form, so a save sends every setting.
fn provider_card(look: Look, id: &str, title: &str, lead: &str, body: &str) -> String {
    let (class, text) = if look.wordpress {
        ("mc-mail-card", "description")
    } else {
        ("ig-card mb-4", "text-sm")
    };
    format!(
        "<section id=\"mc-mail-card-{id}\" class=\"{class}\" aria-labelledby=\"mc-mail-card-{id}-title\">\
         <h3 id=\"mc-mail-card-{id}-title\">{}</h3><p class=\"{text}\">{}</p>{body}</section>",
        escape(title),
        escape(lead)
    )
}

/// The fields `names` of a card, prefilled, in the form's table or stack.
fn card_fields(look: Look, values: &[(String, String)], names: &[&str]) -> String {
    let mut rows = String::new();
    for name in names {
        let value = setting(values, name).unwrap_or("");
        rows.push_str(&look.field(
            name,
            label_of(name),
            &look.input("text", name, value, ""),
            "",
        ));
    }
    look.fields(&rows)
}

/// The secrets of a card, from the offered `states`, or a line saying which mailer shows them.
fn card_secrets(
    look: Look,
    states: &[(String, mail_settings::SecretStatus)],
    names: &[&str],
    hint: &str,
) -> String {
    let mine: Vec<(String, mail_settings::SecretStatus)> = states
        .iter()
        .filter(|(name, _)| names.contains(&name.as_str()))
        .cloned()
        .collect();
    if mine.is_empty() {
        look.note(hint)
    } else {
        secret_table(look, &mine, true)
    }
}

/// Emailit's card body: its key, always in its own labelled box (whichever mailer is chosen). The
/// saved key is shown only by its last four characters; an empty box keeps it, and the key is
/// sealed with the site secret on save. A line says to choose Emailit when it is not the mailer.
fn emailit_body(
    look: Look,
    values: &[(String, String)],
    states: &[(String, mail_settings::SecretStatus)],
) -> String {
    let name = "EMAILIT_API_KEY";
    let saved = match states
        .iter()
        .find(|(n, _)| n.as_str() == name)
        .map(|(_, s)| s)
    {
        Some(mail_settings::SecretStatus::Set(masked)) => {
            look.tone(Tone::Good, &format!("<code>{}</code>", escape(masked)))
        }
        Some(mail_settings::SecretStatus::Unreadable) => look.tone(
            Tone::Bad,
            "cannot be opened with the site secret: enter it again",
        ),
        _ => look.tone(Tone::Bad, "not set"),
    };
    let control = format!(
        "<input type=\"password\" id=\"{name}\" name=\"{name}\" autocomplete=\"new-password\" placeholder=\"leave empty to keep\" class=\"{}\"> <label><input type=\"checkbox\" name=\"clear_{name}\"> remove</label>",
        look.input_class()
    );
    let class = if look.wordpress {
        "description"
    } else {
        "text-xs"
    };
    let note = format!(
        "<p class=\"{class}\">Saved: {saved}. A saved value is shown only by its last four characters. It is sealed with the site secret.</p>"
    );
    let hint = if setting(values, "MAIL_MAILER") == Some("emailit") {
        String::new()
    } else {
        look.note("Choose Emailit as the mailer to enter its key.")
    };
    format!(
        "{}{note}{hint}",
        look.fields(&look.field(name, "Emailit API key", &control, ""))
    )
}

/// The settings form: one card per provider (General, SMTP, Mailgun, SendGrid, SparkPost, Gmail,
/// Outlook), each with its own fields and secrets, then Save. Every setting is in the form, so
/// the save is the same as with one flat form.
fn settings_form(
    look: Look,
    token: &str,
    values: &[(String, String)],
    states: &[(String, mail_settings::SecretStatus)],
) -> String {
    let base = format!("{ADMIN_PATH}{MAIL_PATH}");
    // The Mailer is a choice of every mailer the plugin knows (Emailit among them), with the
    // saved one selected; its name is unchanged.
    let mailer_choice = {
        let saved = setting(values, "MAIL_MAILER");
        let mut options = String::new();
        for m in mail_settings::MAILERS {
            let sel = if Some(m) == saved { " selected" } else { "" };
            options.push_str(&format!("<option value=\"{m}\"{sel}>{m}</option>"));
        }
        format!(
            "<select id=\"MAIL_MAILER\" name=\"MAIL_MAILER\" class=\"{}\">{options}</select>",
            look.input_class()
        )
    };
    let general = {
        let mut rows = String::new();
        for name in [
            "MAIL_DKIM_SELECTOR",
            "MAIL_MAILER",
            "MAIL_FROM_ADDRESS",
            "MAIL_FROM_NAME",
            "MAIL_ENCRYPTION",
        ] {
            if name == "MAIL_MAILER" {
                rows.push_str(&look.field(name, label_of(name), &mailer_choice, ""));
            } else {
                let value = setting(values, name).unwrap_or("");
                rows.push_str(&look.field(
                    name,
                    label_of(name),
                    &look.input("text", name, value, ""),
                    "",
                ));
            }
        }
        look.fields(&rows)
    };
    let smtp = format!(
        "{}{}",
        card_fields(
            look,
            values,
            &["MAIL_HOST", "MAIL_PORT", "MAIL_USERNAME", "MAIL_AUTH"]
        ),
        card_secrets(
            look,
            states,
            &["MAIL_PASSWORD"],
            "Choose SMTP as the mailer to enter its password."
        ),
    );
    let mailgun = format!(
        "{}{}",
        card_fields(look, values, &["MAILGUN_DOMAIN", "MAILGUN_ENDPOINT"]),
        card_secrets(
            look,
            states,
            &["MAILGUN_SECRET"],
            "Choose Mailgun as the mailer to enter its key."
        ),
    );
    let sendgrid = format!(
        "{}{}",
        card_fields(look, values, &["SENDGRID_REGION"]),
        card_secrets(
            look,
            states,
            &["SENDGRID_API_KEY"],
            "Choose SendGrid as the mailer to enter its key."
        ),
    );
    let sparkpost = format!(
        "{}{}",
        card_fields(look, values, &["SPARKPOST_REGION"]),
        card_secrets(
            look,
            states,
            &["SPARKPOST_API_KEY"],
            "Choose SparkPost as the mailer to enter its key."
        ),
    );
    // Gmail and Outlook: the client id and secret, then the connect button (the same link as
    // the Connections table).
    let oauth = |slug: &str, label: &str, field: &str, secret: &str| {
        format!(
            "{}{}{}",
            card_fields(look, values, &[field]),
            card_secrets(
                look,
                states,
                &[secret],
                &format!("Choose {label} as the mailer to enter its client secret.")
            ),
            look.link(
                &format!("{base}/oauth/{slug}/redirect"),
                &format!("Connect {label}"),
                false
            ),
        )
    };
    // The keys of the other mailers (Emailit, Mailjet, Postmark and the rest) keep their own card,
    // so none of them is lost from the form.
    let named = [
        "MAIL_PASSWORD",
        "MAILGUN_SECRET",
        "SENDGRID_API_KEY",
        "SPARKPOST_API_KEY",
        "GMAIL_CLIENT_SECRET",
        "OUTLOOK_CLIENT_SECRET",
        "EMAILIT_API_KEY",
    ];
    let others: Vec<&str> = states
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| !named.contains(name))
        .collect();
    let cards = [
        provider_card(
            look,
            "general",
            "General",
            "Who the mail comes from, and the mailer that sends it.",
            &general,
        ),
        provider_card(
            look,
            "smtp",
            "SMTP",
            "The server and the login for mail sent through an SMTP server.",
            &smtp,
        ),
        provider_card(
            look,
            "mailgun",
            "Mailgun",
            "The domain and endpoint of your Mailgun account, and its key.",
            &mailgun,
        ),
        provider_card(
            look,
            "sendgrid",
            "SendGrid",
            "The region of your SendGrid account, and its key.",
            &sendgrid,
        ),
        provider_card(
            look,
            "sparkpost",
            "SparkPost",
            "The region of your SparkPost account, and its key.",
            &sparkpost,
        ),
        provider_card(
            look,
            "gmail",
            "Gmail",
            "Sends through your Google account: the client id and secret, then connect.",
            &oauth("gmail", "Gmail", "GMAIL_CLIENT_ID", "GMAIL_CLIENT_SECRET"),
        ),
        provider_card(
            look,
            "outlook",
            "Outlook",
            "Sends through your Microsoft account: the client id and secret, then connect.",
            &oauth(
                "outlook",
                "Outlook",
                "OUTLOOK_CLIENT_ID",
                "OUTLOOK_CLIENT_SECRET",
            ),
        ),
        provider_card(
            look,
            "emailit",
            "Emailit",
            "Sends through Emailit with its API key, sealed with the site secret.",
            &emailit_body(look, values, states),
        ),
        provider_card(
            look,
            "other",
            "Other mailers",
            "The key of any other mailer: choose it in General, then enter its key here.",
            &card_secrets(
                look,
                states,
                &others,
                "Choose a mailer that needs a key to enter it here.",
            ),
        ),
    ]
    .concat();
    format!(
        "<form method=\"post\" action=\"{base}/settings\">{}<div class=\"mc-mail-cards\">{cards}</div>{}</form>",
        hidden_token(token),
        look.actions(&look.button("Save the mail settings", true)),
    )
}

/// The secrets the chosen mailer needs, with what is saved for each. A saved value is shown only
/// by its last four characters; when `editable`, each secret has a box for a new value (empty
/// keeps the saved one) and a box to remove it. A value is never shown in full.
fn secret_table(
    look: Look,
    states: &[(String, mail_settings::SecretStatus)],
    editable: bool,
) -> String {
    if states.is_empty() {
        return look.note("Choose a mailer to see the secrets it needs.");
    }
    let mut head = vec!["Secret", "Saved"];
    if editable {
        head.extend(["New value", "Remove"]);
    }
    let rows: Vec<String> = states
        .iter()
        .map(|(name, status)| {
            let saved = match status {
                mail_settings::SecretStatus::NotSet => look.tone(Tone::Bad, "not set"),
                mail_settings::SecretStatus::Set(masked) => {
                    look.tone(Tone::Good, &format!("<code>{}</code>", escape(masked)))
                }
                mail_settings::SecretStatus::Unreadable => look.tone(
                    Tone::Bad,
                    "cannot be opened with the site secret: enter it again",
                ),
            };
            let mut cells = vec![format!("<code>{}</code>", escape(name)), saved];
            if editable {
                cells.push(format!(
                    "<input type=\"password\" name=\"{n}\" autocomplete=\"new-password\" placeholder=\"leave empty to keep\" class=\"{}\">",
                    look.input_class(),
                    n = escape(name)
                ));
                cells.push(format!(
                    "<label><input type=\"checkbox\" name=\"clear_{n}\"> remove</label>",
                    n = escape(name)
                ));
            }
            row(&cells)
        })
        .collect();
    format!(
        "{}{}",
        look.table(&head, &rows),
        look.note("A saved value is shown only by its last four characters. It is sealed with the site secret.")
    )
}

fn log_table(look: Look, rows: &[mail_log::Row]) -> String {
    if rows.is_empty() {
        return look.note("No mail has been sent or refused yet.");
    }
    let cells: Vec<String> = rows
        .iter()
        .map(|row_| {
            let tone = if row_.status == "sent" {
                Tone::Good
            } else {
                Tone::Bad
            };
            let detail = row_
                .provider_id
                .clone()
                .or_else(|| row_.error.clone())
                .unwrap_or_default();
            row(&[
                escape(&row_.created_at.format("%Y-%m-%d %H:%M:%S").to_string()),
                look.tone(tone, &escape(&row_.status)),
                escape(row_.transport.as_deref().unwrap_or("none")),
                escape(&row_.recipients),
                escape(&row_.subject),
                escape(&detail),
            ])
        })
        .collect();
    look.table(
        &["When (UTC)", "Status", "Mailer", "To", "Subject", "Detail"],
        &cells,
    )
}

fn checks_table(look: Look, checks: &[Check]) -> String {
    if checks.is_empty() {
        return look.note("Set the From address to check its domain.");
    }
    let rows: Vec<String> = checks
        .iter()
        .map(|c| {
            let (tone, word) = match c.verdict {
                Verdict::Pass => (Tone::Good, "pass"),
                Verdict::Warn => (Tone::Muted, "warn"),
                Verdict::Fail => (Tone::Bad, "fail"),
            };
            row(&[escape(&c.name), look.tone(tone, word), escape(&c.detail)])
        })
        .collect();
    look.table(&["Check", "Result", "Detail"], &rows)
}

/// The DNS checks of the From domain, looked up from this server on a blocking thread.
async fn domain_checks_for(db: &Database) -> Vec<Check> {
    let values = settings_map(db).await;
    let Some(domain) = setting(&values, "MAIL_FROM_ADDRESS")
        .and_then(mail_auth::domain_of)
        .map(str::to_owned)
    else {
        return Vec::new();
    };
    let selector = setting(&values, "MAIL_DKIM_SELECTOR")
        .unwrap_or("default")
        .to_owned();
    tokio::task::spawn_blocking(move || mail_auth::domain_checks(&domain, &selector))
        .await
        .unwrap_or_default()
}

/// The SMTP settings the probe takes, from the saved values.
fn smtp_config(values: &[(String, String)]) -> Result<SmtpConfig, String> {
    let host = setting(values, "MAIL_HOST")
        .ok_or("MAIL_HOST is not set")?
        .to_owned();
    let port = setting(values, "MAIL_PORT")
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(587);
    let encryption = match setting(values, "MAIL_ENCRYPTION") {
        Some("ssl") => SmtpEncryption::Tls,
        Some("none" | "null") => SmtpEncryption::None,
        _ => SmtpEncryption::StartTls,
    };
    Ok(SmtpConfig {
        host,
        port,
        encryption,
        username: None,
        password: None,
        auth: AuthMechanism::Plain,
    })
}
/// The notice the query carries, in words for the owner: whether it is a success, and the text.
fn notice_text(query: &str) -> Option<(bool, String)> {
    for (key, value) in form_fields(query) {
        let found = match key.as_str() {
            "saved" => (true, "The mail settings are saved.".to_owned()),
            "settings_error" => (false, format!("The settings were not saved: {value}")),
            "connected" => (
                true,
                format!(
                    "{} is connected.",
                    if value == "outlook" { "Outlook" } else { "Gmail" }
                ),
            ),
            "oauth_error" => (
                false,
                "The connection did not complete. Check the client id and secret, then connect again."
                    .to_owned(),
            ),
            "test_sent" => (
                true,
                "The test email was accepted by the transport. Check the log below.".to_owned(),
            ),
            "test_failed" => (false, format!("The test email was not sent: {value}")),
            _ => continue,
        };
        return Some(found);
    }
    None
}

/// The page's tabs: each view with its label, and whether it is the one shown.
fn tab_items(view: &str) -> Vec<(String, String, bool)> {
    let base = format!("{ADMIN_PATH}{MAIL_PATH}");
    [
        ("", "Mail"),
        ("setup", "Setup"),
        ("connectivity", "Connectivity"),
        ("diagnostics", "Diagnostics"),
        ("tester", "Mail tester"),
        ("health", "Health report"),
    ]
    .into_iter()
    .map(|(slug, label)| {
        let href = if slug.is_empty() {
            base.clone()
        } else {
            format!("{base}?view={slug}")
        };
        (href, label.to_owned(), slug == view)
    })
    .collect()
}

/// Whether the Mail plugin (slug `mail`) is active. WordPress shows a plugin's admin menu and
/// pages only while the plugin is active, so the Mail screens exist only then.
async fn mail_plugin_active(request: &Request<'_>) -> bool {
    let Some(plugins) = request.rocket().state::<Arc<Plugins>>() else {
        return false;
    };
    let Ok(installed) = plugins.installed().await else {
        return false;
    };
    installed
        .iter()
        .any(|p| p.manifest.slug == "mail" && p.active)
}

/// Shows the Mail screen in the admin menu, and serves it, only while the Mail plugin is active
/// (WordPress registers a plugin's menu and pages only while it is active). Before each admin
/// request, the screen is registered or taken away to match the plugin.
pub(crate) struct MailScreenShown;

#[rocket::async_trait]
impl Fairing for MailScreenShown {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control Mail screen visibility",
            kind: Kind::Request,
        }
    }

    async fn on_request(&self, request: &mut Request<'_>, _: &mut rocket::Data<'_>) {
        if request.uri().path().segments().next() != Some(ADMIN_SEGMENT) {
            return;
        }
        let active = mail_plugin_active(request).await;
        if let Err(e) = mission_control_core::admin::mail::show_mail_resource(active) {
            log::error!("The Mail screen could not be shown or hidden: {e}");
        }
    }
}

/// Lets a Mail route through only while the Mail plugin is active. Otherwise the request is
/// forwarded, so it answers as an unknown admin page does.
pub(crate) struct MailPluginActive;

#[rocket::async_trait]
impl<'r> FromRequest<'r> for MailPluginActive {
    type Error = ();

    async fn from_request(request: &'r Request<'_>) -> rocket::request::Outcome<Self, Self::Error> {
        if mail_plugin_active(request).await {
            rocket::request::Outcome::Success(MailPluginActive)
        } else {
            rocket::request::Outcome::Forward(Status::NotFound)
        }
    }
}

/// The Mail page for `view`, with the notice (if any) and the form token: a note, the tabs,
/// then the view's section. The page heading is the admin's (one h1 on the page).
pub(crate) async fn fragment(
    db: &Database,
    view: &str,
    step: Option<usize>,
    notice: Option<&str>,
    token: &str,
    look: Look,
) -> String {
    let values = settings_map(db).await;
    let body = match view {
        "setup" => setup_section(look, db, &values, step, token).await,
        "connectivity" => connectivity_section(look, &values).await,
        "diagnostics" => diagnostics_section(look, db, &values).await,
        "tester" => tester_section(look, db, token).await,
        "health" => health_section(look, db, &values).await,
        _ => main_section(look, db, &values, token).await,
    };
    let notice = notice
        .and_then(notice_text)
        .map(|(ok, text)| look.notice(ok, &text))
        .unwrap_or_default();
    let style = if look.wordpress {
        format!("{MAIL_STYLE}{WP_STYLE}")
    } else {
        MAIL_STYLE.to_owned()
    };
    format!(
        "<div class=\"mc-mail\">{style}{}{}{notice}{body}</div>",
        look.note("Choose how mail is sent, check the transport, and read the log."),
        look.tabs(&tab_items(view)),
    )
}

/// The main page: settings, connections, the test email and the log.
async fn main_section(
    look: Look,
    db: &Database,
    values: &[(String, String)],
    token: &str,
) -> String {
    let mailer = setting(values, "MAIL_MAILER");
    let rows = mail_log::recent(db, 100).await.unwrap_or_default();
    let base = format!("{ADMIN_PATH}{MAIL_PATH}");
    // The offered secrets, and Emailit's key, which its card always shows.
    let mut names: Vec<&str> = offered_secrets(mailer).to_vec();
    if !names.contains(&"EMAILIT_API_KEY") {
        names.push("EMAILIT_API_KEY");
    }
    let states = secret_states(db, &names).await;
    let connections: Vec<String> = [
        ("gmail", "Gmail", "GMAIL_REFRESH_TOKEN"),
        ("outlook", "Outlook", "OUTLOOK_REFRESH_TOKEN"),
    ]
    .into_iter()
    .map(|(slug, label, saved)| {
        let connected = setting(values, saved).is_some();
        let status = if connected {
            look.tone(Tone::Good, "connected")
        } else {
            look.tone(Tone::Bad, "not connected")
        };
        row(&[
            escape(label),
            status,
            look.link(
                &format!("{base}/oauth/{slug}/redirect"),
                &format!("Connect {label}"),
                false,
            ),
        ])
    })
    .collect();
    let test_form = format!(
        "<form method=\"post\" action=\"{base}/test\">{}{}{}</form>",
        hidden_token(token),
        look.fields(&look.field(
            "to",
            "Send a test email to",
            &look.input("email", "to", "", " required"),
            "",
        )),
        look.actions(&look.button("Send the test email", true)),
    );
    let settings = settings_form(look, token, values, &states);
    [
        look.section(
            "mc-mail-settings",
            "Settings",
            "Where mail comes from and how it is sent. Secrets are saved sealed with the site secret.",
            &settings,
        ),
        look.section(
            "mc-mail-connections",
            "Connections",
            "Gmail and Outlook send through your account. Connect once; the refresh token is saved sealed.",
            &look.table(&["Provider", "Status", "Action"], &connections),
        ),
        look.card_section(
            "mc-mail-test",
            "Test email",
            "Send one message through the saved transport. The attempt is logged below.",
            &test_form,
        ),
        look.section(
            "mc-mail-log",
            "Log",
            "The last 100 attempts, sent or refused.",
            &log_table(look, &rows),
        ),
    ]
    .concat()
}

/// The wizard's steps. Each step saves its own settings and moves on; step 6 is done.
const WIZARD_STEPS: [&str; 5] = [
    "Choose a mailer",
    "Sender address",
    "Transport",
    "Secrets and connection",
    "Send a test email",
];

/// The settings a step saves (step 3 depends on the mailer).
fn step_fields(step: usize, mailer: Option<&str>) -> Vec<&'static str> {
    match step {
        1 => vec!["MAIL_MAILER"],
        2 => vec!["MAIL_FROM_ADDRESS", "MAIL_FROM_NAME", "MAIL_DKIM_SELECTOR"],
        3 => match mailer {
            Some("smtp") => vec![
                "MAIL_HOST",
                "MAIL_PORT",
                "MAIL_ENCRYPTION",
                "MAIL_USERNAME",
                "MAIL_AUTH",
            ],
            Some("mailgun") => vec!["MAILGUN_DOMAIN", "MAILGUN_ENDPOINT"],
            Some("sendgrid") => vec!["SENDGRID_REGION"],
            Some("sparkpost") => vec!["SPARKPOST_REGION"],
            Some("gmail") => vec!["GMAIL_CLIENT_ID"],
            Some("outlook") => vec!["OUTLOOK_CLIENT_ID"],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}
async fn setup_section(
    look: Look,
    db: &Database,
    values: &[(String, String)],
    step: Option<usize>,
    token: &str,
) -> String {
    let mailer = setting(values, "MAIL_MAILER");
    let states = secret_states(db, needed_secrets(mailer, values)).await;
    let secrets_ok = secrets_ready(&states);
    let connected = match mailer {
        Some("gmail") => setting(values, "GMAIL_REFRESH_TOKEN").is_some(),
        Some("outlook") => setting(values, "OUTLOOK_REFRESH_TOKEN").is_some(),
        _ => true,
    };
    let sent = mail_log::recent(db, 100)
        .await
        .unwrap_or_default()
        .iter()
        .any(|r| r.status == "sent");
    // The step to show: the one asked for, else the first not done.
    let done = [
        mailer.is_some(),
        setting(values, "MAIL_FROM_ADDRESS").is_some(),
        setting(values, "MAIL_HOST").is_some() || mailer != Some("smtp") && mailer.is_some(),
        secrets_ok && connected,
        sent,
    ];
    let first_open = done
        .iter()
        .position(|d| !d)
        .map(|i| i + 1)
        .unwrap_or(WIZARD_STEPS.len() + 1);
    let current = step.unwrap_or(first_open).clamp(1, WIZARD_STEPS.len() + 1);
    let base = format!("{ADMIN_PATH}{MAIL_PATH}");
    let steps: Vec<(String, String, bool)> = WIZARD_STEPS
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let n = i + 1;
            let mark = if done[i] { "done" } else { "to do" };
            (
                format!("{base}?view=setup&amp;step={n}"),
                format!("{n}. {title} ({mark})"),
                n == current,
            )
        })
        .collect();
    let body = if current > WIZARD_STEPS.len() {
        format!(
            "{}<p>{}</p>",
            look.notice(true, "Mail is set up: a test email has been sent."),
            look.link(&base, "Open the Mail page", true)
        )
    } else {
        let mut rows = String::new();
        let mut extra = String::new();
        match current {
            1 => {
                let mut options = String::new();
                for m in mail_settings::MAILERS {
                    let sel = if Some(m) == mailer { " selected" } else { "" };
                    options.push_str(&format!("<option value=\"{m}\"{sel}>{m}</option>"));
                }
                let select = format!(
                    "<select id=\"MAIL_MAILER\" name=\"MAIL_MAILER\" class=\"{}\">{options}</select>",
                    look.input_class()
                );
                rows.push_str(&look.field("MAIL_MAILER", "Mailer", &select, ""));
            }
            2 => {
                for name in step_fields(2, mailer) {
                    let value = setting(values, name).unwrap_or("");
                    rows.push_str(&look.field(
                        name,
                        label_of(name),
                        &look.input("text", name, value, ""),
                        "",
                    ));
                }
            }
            3 => {
                let fields = step_fields(3, mailer);
                if fields.is_empty() {
                    extra.push_str(&look.note("This mailer needs no transport settings."));
                }
                for name in fields {
                    let value = setting(values, name).unwrap_or("");
                    rows.push_str(&look.field(
                        name,
                        label_of(name),
                        &look.input("text", name, value, ""),
                        "",
                    ));
                }
            }
            4 => {
                extra.push_str(&secret_table(look, &states, false));
                if matches!(mailer, Some("gmail" | "outlook")) {
                    let slug = mailer.unwrap_or("gmail");
                    extra.push_str(&look.link(
                        &format!("{base}/oauth/{slug}/redirect"),
                        &format!("Connect {slug}"),
                        false,
                    ));
                }
                extra.push_str(&look.note(
                    "Enter any missing secret on the Mail settings screen, then reload this step.",
                ));
            }
            _ => {
                extra.push_str(
                    &look.note("Send the test email from the Mail page to finish the set-up."),
                );
                extra.push_str(&look.link(&base, "Open the Mail page", false));
            }
        }
        let fields = if rows.is_empty() {
            String::new()
        } else {
            look.fields(&rows)
        };
        let buttons = if current <= 4 {
            let back = if current > 1 {
                look.link(
                    &format!("{base}?view=setup&amp;step={}", current - 1),
                    "Back",
                    false,
                )
            } else {
                String::new()
            };
            look.actions(&format!("{back}{}", look.button("Save and continue", true)))
        } else {
            String::new()
        };
        format!(
            "{}<form method=\"post\" action=\"{base}/wizard\">{}<input type=\"hidden\" name=\"step\" value=\"{current}\">{fields}{extra}{buttons}</form>",
            look.sub(&format!(
                "Step {current} of {}: {}",
                WIZARD_STEPS.len(),
                WIZARD_STEPS[current - 1]
            )),
            hidden_token(token),
        )
    };
    look.section(
        "mc-mail-setup",
        "Setup",
        "Five steps, each saved as you go. A step that is done is marked.",
        &format!("{}{body}", look.tabs(&steps)),
    )
}

async fn connectivity_section(look: Look, values: &[(String, String)]) -> String {
    let mailer = setting(values, "MAIL_MAILER").unwrap_or("");
    let body = if mailer != "smtp" {
        look.note(&format!(
            "The mailer is {}. The check says hello to an SMTP server, so it applies to SMTP only; send the test email to check an API transport.",
            if mailer.is_empty() { "not set" } else { mailer }
        ))
    } else {
        match smtp_config(values) {
            Err(why) => look.notice(false, &why),
            Ok(config) => {
                let result = tokio::task::spawn_blocking(move || smtp_probe(&config))
                    .await
                    .unwrap_or_else(|_| Err("the check could not run".to_owned()));
                match result {
                    Ok(probe) => {
                        let facts = [
                            ("Greeting", escape(&probe.greeting)),
                            ("Encrypted", yes_no(probe.encrypted).to_owned()),
                            (
                                "STARTTLS offered",
                                yes_no(probe.starttls_offered).to_owned(),
                            ),
                            ("AUTH mechanisms", escape(&probe.auth.join(", "))),
                        ];
                        let rows: Vec<String> = facts
                            .into_iter()
                            .map(|(name, value)| row(&[escape(name), value]))
                            .collect();
                        format!(
                            "{}{}{}",
                            look.notice(true, "The server answered."),
                            look.table(&["Check", "Result"], &rows),
                            look.note("No login was attempted and no mail was sent.")
                        )
                    }
                    Err(why) => look.notice(false, &format!("The check failed: {why}")),
                }
            }
        }
    };
    look.section(
        "mc-mail-connectivity",
        "Connectivity",
        "Checks that the SMTP server answers. No login is attempted and no mail is sent.",
        &body,
    )
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

async fn diagnostics_section(look: Look, db: &Database, values: &[(String, String)]) -> String {
    let mut checks: Vec<(bool, String)> = Vec::new();
    let mailer = setting(values, "MAIL_MAILER");
    checks.push((
        mailer.is_some_and(|m| mail_settings::MAILERS.contains(&m)),
        "A mailer is named (MAIL_MAILER).".into(),
    ));
    let from_ok = setting(values, "MAIL_FROM_ADDRESS")
        .is_some_and(|a| mail_settings::validate("MAIL_FROM_ADDRESS", a).is_ok());
    checks.push((
        from_ok,
        "The From address is set and valid (MAIL_FROM_ADDRESS).".into(),
    ));
    for (name, status) in secret_states(db, needed_secrets(mailer, values)).await {
        let ok = matches!(status, mail_settings::SecretStatus::Set(_));
        checks.push((
            ok,
            format!("The secret {name} is saved and opens with the site secret."),
        ));
    }
    if mailer == Some("gmail") {
        checks.push((
            setting(values, "GMAIL_REFRESH_TOKEN").is_some(),
            "Gmail is connected.".into(),
        ));
    }
    if mailer == Some("outlook") {
        checks.push((
            setting(values, "OUTLOOK_REFRESH_TOKEN").is_some(),
            "Outlook is connected.".into(),
        ));
    }
    let rows = mail_log::recent(db, 50).await.unwrap_or_default();
    let failures = rows.iter().filter(|r| r.status == "failed").count();
    checks.push((
        failures == 0,
        format!("No failed mail in the last 50 attempts ({failures} failed)."),
    ));
    let cells: Vec<String> = checks
        .iter()
        .map(|(ok, text)| {
            row(&[
                escape(text),
                if *ok {
                    look.tone(Tone::Good, "pass")
                } else {
                    look.tone(Tone::Bad, "fail")
                },
            ])
        })
        .collect();
    let body = format!(
        "{}{}",
        look.table(&["Check", "Result"], &cells),
        look.note("The mail is tested for real by the test email on the Mail page.")
    );
    look.section(
        "mc-mail-diagnostics",
        "Diagnostics",
        "Checks the settings this page can test without sending mail.",
        &body,
    )
}

async fn tester_section(look: Look, db: &Database, token: &str) -> String {
    let last = get_option(db, TESTER_LAST).await.ok().flatten();
    let result = match last {
        Some(value) => {
            let score = value.get("score").and_then(Value::as_u64).unwrap_or(0);
            let sent = value
                .get("sent")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let checks: Vec<Check> = value
                .get("checks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|c| Check {
                    name: c
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    verdict: match c.get("verdict").and_then(Value::as_str) {
                        Some("pass") => Verdict::Pass,
                        Some("warn") => Verdict::Warn,
                        _ => Verdict::Fail,
                    },
                    detail: c
                        .get("detail")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                })
                .collect();
            format!(
                "{}<p>{}</p><p>Score: <strong>{score} / 100</strong> (from the local checks; no external service).</p>{}",
                look.sub("Last result"),
                escape(&sent),
                checks_table(look, &checks)
            )
        }
        None => String::new(),
    };
    let form = format!(
        "<form method=\"post\" action=\"{ADMIN_PATH}{MAIL_PATH}/tester\">{}{}{}</form>",
        hidden_token(token),
        look.fields(&look.field(
            "to",
            "Address to send the test to",
            &look.input("email", "to", "", " required"),
            "",
        )),
        look.actions(&look.button("Send and score", true)),
    );
    look.section(
        "mc-mail-tester",
        "Mail tester",
        "The test email is sent to the address you give. The score comes from the local checks: SPF, DKIM and DMARC of the From domain, and the message's own headers and body.",
        &format!("{form}{result}"),
    )
}

async fn health_section(look: Look, db: &Database, _values: &[(String, String)]) -> String {
    let rows = mail_log::recent(db, 500).await.unwrap_or_default();
    let sent = rows
        .iter()
        .filter(|r| r.status == Outcome::Sent.as_str())
        .count();
    let failed = rows.len() - sent;
    let last_failure = rows
        .iter()
        .find(|r| r.status == Outcome::Failed.as_str())
        .and_then(|r| r.error.clone())
        .unwrap_or_else(|| "none".to_owned());
    let checks = domain_checks_for(db).await;
    let log_rows = [
        row(&[
            escape(&format!("Sent (last {} attempts)", rows.len())),
            escape(&sent.to_string()),
        ]),
        row(&[escape("Failed"), escape(&failed.to_string())]),
        row(&[escape("Last failure"), escape(&last_failure)]),
    ];
    let body = format!(
        "{}{}{}{}",
        look.sub("Sending domain"),
        checks_table(look, &checks),
        look.sub("Mail log"),
        look.table(&["Measure", "Value"], &log_rows),
    ) + &look.note(
        "SPF, DKIM and DMARC are looked up from this server's own DNS; no external service is used.",
    );
    look.section(
        "mc-mail-health",
        "Health report",
        "The sending domain's DNS records, and the recent log, read from this server.",
        &body,
    )
}

/// Draws the Mail sections into the Mail page, before Ignite's first card.
pub(crate) struct MailViews;

#[rocket::async_trait]
impl Fairing for MailViews {
    fn info(&self) -> Info {
        Info {
            name: "Mission Control mail screen",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, request: &'r Request<'_>, response: &mut Response<'r>) {
        let path = request.uri().path();
        let base = format!("{ADMIN_PATH}{MAIL_PATH}");
        if request.method() != Method::Get
            || response.status() != Status::Ok
            || !(path.as_str() == base || path.as_str() == format!("{base}/"))
            || response.content_type() != Some(ContentType::HTML)
        {
            return;
        }
        let Some(db) = request.rocket().state::<Arc<Database>>() else {
            return;
        };
        let (Some(user), Some(token)) = (
            request.guard::<AdminUser>().await.succeeded(),
            request.guard::<CsrfToken>().await.succeeded(),
        ) else {
            return;
        };
        if !user.can(MANAGE_OPTIONS) {
            return;
        }
        let query = request
            .uri()
            .query()
            .map(|q| q.as_str().to_owned())
            .unwrap_or_default();
        let view = form_fields(&query)
            .into_iter()
            .find(|(k, _)| k == "view")
            .map(|(_, v)| v)
            .unwrap_or_default();
        let step = form_fields(&query)
            .into_iter()
            .find(|(k, _)| k == "step")
            .and_then(|(_, v)| v.parse::<usize>().ok());
        let block = fragment(
            db,
            &view,
            step,
            Some(&query),
            token.value(),
            Look::of(&user),
        )
        .await;
        let Ok(html) = response.body_mut().to_string().await else {
            return;
        };
        let html = match html.find(CARD) {
            Some(at) => format!("{}{block}{}", &html[..at], &html[at..]),
            None => html,
        };
        response.set_sized_body(html.len(), Cursor::new(html));
    }
}

/// `POST /mc-admin/mail/wizard`: saves one step's settings, then goes to the next step.
#[rocket::post("/mail/wizard", data = "<body>")]
async fn wizard_step(
    _active: MailPluginActive,
    user: AdminUser,
    token: CsrfToken,
    db: &State<Arc<Database>>,
    body: String,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    let fields = form_fields(&body);
    if !token_matches(&token, field(&fields, "_token")) {
        return Err(expired());
    }
    if !user.can(MANAGE_OPTIONS) {
        return Err(forbidden());
    }
    let step = field(&fields, "step")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1);
    let values = settings_map(db).await;
    let mailer_now = field(&fields, "MAIL_MAILER")
        .map(str::to_owned)
        .or_else(|| setting(&values, "MAIL_MAILER").map(str::to_owned));
    let saved: Vec<(String, String)> = step_fields(step, mailer_now.as_deref())
        .into_iter()
        .map(|name| {
            (
                name.to_owned(),
                field(&fields, name).unwrap_or("").to_owned(),
            )
        })
        .collect();
    Ok(
        match mail_settings::save(db, &saved, &[], &site_secret()).await {
            Ok(()) => Redirect::to(page_url(&format!("view=setup&step={}", step + 1))),
            Err(why) => Redirect::to(page_url(&format!(
                "view=setup&step={step}&settings_error={}",
                rocket::http::RawStr::new(&why).percent_encode()
            ))),
        },
    )
}

/// `POST /mc-admin/mail/settings`: saves the non-secret settings (each one checked).
#[rocket::post("/mail/settings", data = "<body>")]
async fn save_settings(
    _active: MailPluginActive,
    user: AdminUser,
    token: CsrfToken,
    db: &State<Arc<Database>>,
    body: String,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    let fields = form_fields(&body);
    if !token_matches(&token, field(&fields, "_token")) {
        return Err(expired());
    }
    if !user.can(MANAGE_OPTIONS) {
        return Err(forbidden());
    }
    let mut values: Vec<(String, String)> = FORM_NAMES
        .iter()
        .map(|name| {
            (
                name.to_string(),
                field(&fields, name).unwrap_or("").to_owned(),
            )
        })
        .collect();
    // A secret is entered here and sealed on save; an empty one keeps the saved value.
    for name in mail_settings::SECRETS {
        if let Some(value) = field(&fields, name) {
            values.push((name.to_owned(), value.to_owned()));
        }
    }
    let clear: Vec<String> = mail_settings::SECRETS
        .iter()
        .filter(|name| field(&fields, &format!("clear_{name}")).is_some())
        .map(|name| (*name).to_owned())
        .collect();
    Ok(
        match mail_settings::save(db, &values, &clear, &site_secret()).await {
            Ok(()) => Redirect::to(page_url("saved=1")),
            Err(why) => Redirect::to(page_url(&format!(
                "settings_error={}",
                rocket::http::RawStr::new(&why).percent_encode()
            ))),
        },
    )
}

/// `POST /mc-admin/mail/test`: sends a test email through the transport (logged either way).
#[rocket::post("/mail/test", data = "<body>")]
async fn send_test(
    _active: MailPluginActive,
    user: AdminUser,
    token: CsrfToken,
    db: &State<Arc<Database>>,
    hooks: &State<Arc<Hooks>>,
    body: String,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    let fields = form_fields(&body);
    if !token_matches(&token, field(&fields, "_token")) {
        return Err(expired());
    }
    if !user.can(MANAGE_OPTIONS) {
        return Err(forbidden());
    }
    let to = field(&fields, "to").unwrap_or("").trim().to_owned();
    let message = MailMessage::text(
        to,
        "Mail test from Mission Control",
        "This is a test email from Mission Control. If you can read it, the mail transport works.",
    );
    Ok(match mc_send_mail(db, hooks, message).await {
        Ok(_) => Redirect::to(page_url("test_sent=1")),
        Err(why) => Redirect::to(page_url(&format!(
            "test_failed={}",
            rocket::http::RawStr::new(&why.to_string()).percent_encode()
        ))),
    })
}

/// `POST /mc-admin/mail/tester`: sends the test email to the address given, scores the sender
/// from the local checks, and keeps the result for the tester view.
#[rocket::post("/mail/tester", data = "<body>")]
async fn score_test(
    _active: MailPluginActive,
    user: AdminUser,
    token: CsrfToken,
    db: &State<Arc<Database>>,
    hooks: &State<Arc<Hooks>>,
    body: String,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    let fields = form_fields(&body);
    if !token_matches(&token, field(&fields, "_token")) {
        return Err(expired());
    }
    if !user.can(MANAGE_OPTIONS) {
        return Err(forbidden());
    }
    let values = settings_map(db).await;
    let from = setting(&values, "MAIL_FROM_ADDRESS")
        .unwrap_or("")
        .to_owned();
    let to = field(&fields, "to").unwrap_or("").trim().to_owned();
    let subject = "Mail tester from Mission Control".to_owned();
    let message = MailMessage {
        from: (!from.is_empty()).then(|| from.clone()),
        to: vec![to],
        subject: subject.clone(),
        text: Some("This is a test email from Mission Control, sent to be scored.".to_owned()),
        html: Some(
            "<p>This is a test email from Mission Control, sent to be scored.</p>".to_owned(),
        ),
        ..MailMessage::default()
    };
    let sent = match mc_send_mail(db, hooks, message).await {
        Ok(id) => format!("The transport accepted the test email ({id})."),
        Err(why) => format!("The test email was not sent: {why}"),
    };
    let mut checks = mail_auth::message_checks(mail_auth::domain_of(&from), &subject, true, true);
    checks.extend(domain_checks_for(db).await);
    let score = mail_auth::score(&checks);
    let stored = json!({
        "sent": sent,
        "score": score,
        "checks": checks.iter().map(|c| json!({
            "name": c.name,
            "verdict": match c.verdict { Verdict::Pass => "pass", Verdict::Warn => "warn", Verdict::Fail => "fail" },
            "detail": c.detail,
        })).collect::<Vec<_>>(),
    });
    set_option(db, TESTER_LAST, &stored)
        .await
        .map_err(|_| unavailable("The tester result could not be saved."))?;
    Ok(Redirect::to(page_url("view=tester")))
}

/// `GET /mc-admin/mail/oauth/<provider>/redirect`: sends the admin to the provider.
#[rocket::get("/mail/oauth/<provider>/redirect")]
async fn redirect(
    _active: MailPluginActive,
    user: AdminUser,
    db: &State<Arc<Database>>,
    provider: &str,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    let provider = provider_or_404(provider)?;
    if !user.can(MANAGE_OPTIONS) {
        return Err(forbidden());
    }
    let client_id = text_option(db, provider.client_id_option)
        .await
        .ok_or_else(|| {
            unavailable(&format!(
                "Set {} in the Mail settings before you connect {}.",
                provider.client_id_option, provider.label
            ))
        })?;
    let site = site_url(db)
        .await
        .ok_or_else(|| unavailable("The site address is not set."))?;
    let state = uuid::Uuid::new_v4().simple().to_string();
    set_option(db, provider.state_option, &json!({ "state": state }))
        .await
        .map_err(|_| unavailable("The connection could not be started."))?;
    let redirect_uri = format!("{site}{ADMIN_PATH}/mail/oauth/{}/callback", provider.slug);
    Ok(Redirect::to(mail_oauth::authorize_url(
        &provider,
        &client_id,
        &redirect_uri,
        &state,
    )))
}

/// `GET /mc-admin/mail/oauth/<provider>/callback`: checks the state (used once), exchanges the
/// code, and keeps the refresh token sealed with the site secret.
#[rocket::get("/mail/oauth/<provider>/callback?<code>&<state>&<error>")]
async fn callback(
    _active: MailPluginActive,
    user: AdminUser,
    db: &State<Arc<Database>>,
    provider: &str,
    code: Option<&str>,
    state: Option<&str>,
    error: Option<&str>,
) -> Result<Redirect, (Status, RawHtml<String>)> {
    let provider = provider_or_404(provider)?;
    if !user.can(MANAGE_OPTIONS) {
        return Err(forbidden());
    }
    if error.is_some() {
        return Ok(Redirect::to(page_url(&format!(
            "oauth_error={}",
            provider.slug
        ))));
    }
    let expected = match get_option(db, provider.state_option).await {
        Ok(Some(value)) => value
            .get("state")
            .and_then(Value::as_str)
            .map(str::to_owned),
        _ => None,
    };
    let _ = delete_option(db, provider.state_option).await;
    let (Some(expected), Some(state), Some(code)) = (expected, state, code) else {
        return Err(unavailable(
            "The connection is not valid. Start it again from the Mail page.",
        ));
    };
    if expected != state {
        return Err(unavailable(
            "The connection is not valid. Start it again from the Mail page.",
        ));
    }
    let client_id = text_option(db, provider.client_id_option)
        .await
        .ok_or_else(|| unavailable("The client id is not set in the Mail settings."))?;
    let secret = site_secret();
    if secret.is_empty() {
        return Err(unavailable(
            "The site secret (IGNITE_SECRET_KEY) is not set.",
        ));
    }
    // The client secret is a Mail setting, saved sealed: it is opened here, for this exchange only.
    let client_secret = mail_settings::open_secret(db, provider.client_secret_option, &secret)
        .await
        .map_err(|why| unavailable(&why))?
        .ok_or_else(|| {
            unavailable(&format!(
                "Enter {} in the Mail settings before you connect {}.",
                provider.client_secret_option, provider.label
            ))
        })?;
    let site = site_url(db)
        .await
        .ok_or_else(|| unavailable("The site address is not set."))?;
    let redirect_uri = format!("{site}{ADMIN_PATH}/mail/oauth/{}/callback", provider.slug);
    let (token_url, code, client_id) = (provider.token_url.to_owned(), code.to_owned(), client_id);
    // The exchange waits on the network: it runs on a blocking thread, never on the async one.
    let refresh = tokio::task::spawn_blocking(move || {
        mail_oauth::exchange_code(&token_url, &client_id, &client_secret, &code, &redirect_uri)
    })
    .await
    .map_err(|_| unavailable("The connection could not be completed."))?;
    match refresh {
        Ok(token) => {
            let sealed = mission_control_core::secrets::seal(&secret, &token)
                .map_err(|_| unavailable("The connection could not be saved."))?;
            set_option(db, provider.refresh_option, &json!(sealed))
                .await
                .map_err(|_| unavailable("The connection could not be saved."))?;
            Ok(Redirect::to(page_url(&format!(
                "connected={}",
                provider.slug
            ))))
        }
        Err(why) => {
            log::warn!("mail connection for {} failed: {why}", provider.slug);
            Ok(Redirect::to(page_url(&format!(
                "oauth_error={}",
                provider.slug
            ))))
        }
    }
}

/// The routes of the Mail screens (the page itself is the Ignite resource's).
pub(crate) fn routes() -> Vec<Route> {
    rocket::routes![
        save_settings,
        wizard_step,
        send_test,
        score_test,
        redirect,
        callback
    ]
}
