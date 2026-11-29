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
use mission_control_core::plugins::{AuthMechanism, SmtpConfig, SmtpEncryption, smtp_probe};
use orbit_orm::Database;
use rocket::fairing::{Fairing, Info, Kind};
use rocket::http::{ContentType, Method, Status};
use rocket::request::Request;
use rocket::response::Redirect;
use rocket::response::content::RawHtml;
use rocket::{Response, Route, State};
use serde_json::{Value, json};

use super::media::{escape, token_matches};
use super::{ADMIN_PATH, error_page};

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

/// The settings form: one input per setting, prefilled.
fn settings_form(token: &str, values: &[(String, String)], secret_html: &str) -> String {
    let mut html = format!(
        "<form method=\"post\" action=\"{ADMIN_PATH}{MAIL_PATH}/settings\">\
         <input type=\"hidden\" name=\"_token\" value=\"{}\">",
        escape(token)
    );
    for name in FORM_NAMES {
        let value = setting(values, name).unwrap_or("");
        html.push_str(&format!(
            "<p><label for=\"{name}\">{}</label><input id=\"{name}\" name=\"{name}\" value=\"{}\"></p>",
            escape(label_of(name)),
            escape(value)
        ));
    }
    html.push_str(secret_html);
    html.push_str("<p><button type=\"submit\">Save the mail settings</button></p></form>");
    html
}

/// The secrets the chosen mailer needs, with what is saved for each.
/// The secrets the chosen mailer needs: what is saved for each (masked: the last four characters
/// only). When `editable`, each has an input for a new value and a box to remove it; an empty input
/// keeps the saved value. A value is never shown in full.
fn secret_table(states: &[(String, mail_settings::SecretStatus)], editable: bool) -> String {
    if states.is_empty() {
        return "<p class=\"muted\">Choose a mailer to see the secrets it needs.</p>".to_owned();
    }
    let mut html = String::from("<h3>Secrets</h3><table><tr><th>Secret</th><th>Saved</th>");
    if editable {
        html.push_str("<th>New value</th><th>Remove</th>");
    }
    html.push_str("</tr>");
    for (name, status) in states {
        let saved = match status {
            mail_settings::SecretStatus::NotSet => "<span class=\"bad\">not set</span>".to_owned(),
            mail_settings::SecretStatus::Set(masked) => {
                format!(
                    "<span class=\"good\"><code>{}</code></span>",
                    escape(masked)
                )
            }
            mail_settings::SecretStatus::Unreadable => {
                "<span class=\"bad\">cannot be opened with the site secret: enter it again</span>"
                    .to_owned()
            }
        };
        html.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{saved}</td>",
            escape(name)
        ));
        if editable {
            html.push_str(&format!(
                "<td><input type=\"password\" name=\"{n}\" autocomplete=\"new-password\" placeholder=\"leave empty to keep\"></td>\
                 <td><label><input type=\"checkbox\" name=\"clear_{n}\"> remove</label></td>",
                n = escape(name)
            ));
        }
        html.push_str("</tr>");
    }
    html.push_str("</table><p class=\"muted\">A saved value is shown only by its last four characters. It is sealed with the site secret.</p>");
    html
}

fn log_table(rows: &[mail_log::Row]) -> String {
    if rows.is_empty() {
        return "<p class=\"muted\">No mail has been sent or refused yet.</p>".to_owned();
    }
    let mut html = String::from(
        "<table><tr><th>When (UTC)</th><th>Status</th><th>Mailer</th><th>To</th><th>Subject</th><th>Detail</th></tr>",
    );
    for row in rows {
        let class = if row.status == "sent" { "good" } else { "bad" };
        let detail = row
            .provider_id
            .clone()
            .or_else(|| row.error.clone())
            .unwrap_or_default();
        html.push_str(&format!(
            "<tr><td>{}</td><td class=\"{class}\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            row.created_at.format("%Y-%m-%d %H:%M:%S"),
            escape(&row.status),
            escape(row.transport.as_deref().unwrap_or("none")),
            escape(&row.recipients),
            escape(&row.subject),
            escape(&detail),
        ));
    }
    html.push_str("</table>");
    html
}

fn checks_table(checks: &[Check]) -> String {
    if checks.is_empty() {
        return "<p class=\"muted\">Set the From address to check its domain.</p>".to_owned();
    }
    let mut html = String::from("<table><tr><th>Check</th><th>Result</th><th>Detail</th></tr>");
    for c in checks {
        let (class, word) = match c.verdict {
            Verdict::Pass => ("good", "pass"),
            Verdict::Warn => ("muted", "warn"),
            Verdict::Fail => ("bad", "fail"),
        };
        html.push_str(&format!(
            "<tr><td>{}</td><td class=\"{class}\">{word}</td><td>{}</td></tr>",
            escape(&c.name),
            escape(&c.detail)
        ));
    }
    html.push_str("</table>");
    html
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

/// The notice the query carries, in words for the owner.
fn notice_text(query: &str) -> Option<String> {
    for (key, value) in form_fields(query) {
        let text = match key.as_str() {
            "saved" => "The mail settings are saved.".to_owned(),
            "settings_error" => format!("The settings were not saved: {value}"),
            "connected" => format!(
                "{} is connected.",
                if value == "outlook" { "Outlook" } else { "Gmail" }
            ),
            "oauth_error" => "The connection did not complete. Check the client id and secret, then connect again.".to_owned(),
            "test_sent" => "The test email was accepted by the transport. Check the log below.".to_owned(),
            "test_failed" => format!("The test email was not sent: {value}"),
            _ => continue,
        };
        return Some(text);
    }
    None
}

fn tabs(view: &str) -> String {
    let items = [
        ("", "Mail"),
        ("setup", "Setup"),
        ("connectivity", "Connectivity"),
        ("diagnostics", "Diagnostics"),
        ("tester", "Mail tester"),
        ("health", "Health report"),
    ];
    let mut html = String::from("<nav class=\"mc-mail-tabs\">");
    for (slug, label) in items {
        let current = if slug == view {
            " aria-current=\"page\""
        } else {
            ""
        };
        let href = if slug.is_empty() {
            format!("{ADMIN_PATH}{MAIL_PATH}")
        } else {
            format!("{ADMIN_PATH}{MAIL_PATH}?view={slug}")
        };
        html.push_str(&format!("<a href=\"{href}\"{current}>{label}</a> "));
    }
    html.push_str("</nav>");
    html
}

/// The Mail sections for `view`, with the notice (if any) and the form token.
pub(crate) async fn fragment(
    db: &Database,
    view: &str,
    step: Option<usize>,
    notice: Option<&str>,
    token: &str,
) -> String {
    let values = settings_map(db).await;
    let body = match view {
        "setup" => setup_section(db, &values, step, token).await,
        "connectivity" => connectivity_section(&values).await,
        "diagnostics" => diagnostics_section(db, &values).await,
        "tester" => tester_section(db, token).await,
        "health" => health_section(db, &values).await,
        _ => main_section(db, &values, token).await,
    };
    let notice = notice
        .and_then(notice_text)
        .map(|n| format!("<p class=\"notice\" role=\"status\">{}</p>", escape(&n)))
        .unwrap_or_default();
    format!(
        "<div class=\"mc-mail\"><h1>Mail</h1>{}{notice}{body}</div>",
        tabs(view)
    )
}

async fn main_section(db: &Database, values: &[(String, String)], token: &str) -> String {
    let mailer = setting(values, "MAIL_MAILER");
    let rows = mail_log::recent(db, 100).await.unwrap_or_default();
    let gmail = setting(values, "GMAIL_REFRESH_TOKEN").is_some();
    let outlook = setting(values, "OUTLOOK_REFRESH_TOKEN").is_some();
    let base = format!("{ADMIN_PATH}{MAIL_PATH}");
    let states = secret_states(db, needed_secrets(mailer, values)).await;
    format!(
        "<h2>Settings</h2>{settings}\
         <h2>Connections</h2>\
         <p>Gmail: {g} <a href=\"{base}/oauth/gmail/redirect\">Connect Gmail</a></p>\
         <p>Outlook: {o} <a href=\"{base}/oauth/outlook/redirect\">Connect Outlook</a></p>\
         <h2>Test email</h2>\
         <form method=\"post\" action=\"{base}/test\"><input type=\"hidden\" name=\"_token\" value=\"{csrf}\">\
         <p><label for=\"to\">Send a test email to</label><input id=\"to\" name=\"to\" type=\"email\" required></p>\
         <p><button type=\"submit\">Send the test email</button></p></form>\
         <h2>Log</h2>{log}",
        settings = settings_form(token, values, &secret_table(&states, true)),
        g = if gmail {
            "<span class=\"good\">connected</span>"
        } else {
            "<span class=\"bad\">not connected</span>"
        },
        o = if outlook {
            "<span class=\"good\">connected</span>"
        } else {
            "<span class=\"bad\">not connected</span>"
        },
        csrf = escape(token),
        log = log_table(&rows),
    )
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
    let mut nav = String::from("<ol class=\"mc-wizard\">");
    for (i, title) in WIZARD_STEPS.iter().enumerate() {
        let n = i + 1;
        let mark = if done[i] { "[done]" } else { "[to do]" };
        let style = if n == current {
            " aria-current=\"step\""
        } else {
            ""
        };
        nav.push_str(&format!(
            "<li{style}><a href=\"{ADMIN_PATH}{MAIL_PATH}?view=setup&amp;step={n}\">{mark} {}</a></li>",
            escape(title)
        ));
    }
    nav.push_str("</ol>");
    let base = format!("{ADMIN_PATH}{MAIL_PATH}");
    let body = if current > WIZARD_STEPS.len() {
        format!(
            "<p class=\"good\">Mail is set up: a test email has been sent. <a href=\"{base}\">Open the Mail page</a>.</p>"
        )
    } else {
        let mut form = format!(
            "<h2>Step {current} of {}: {}</h2><form method=\"post\" action=\"{base}/wizard\">\
             <input type=\"hidden\" name=\"_token\" value=\"{}\"><input type=\"hidden\" name=\"step\" value=\"{current}\">",
            WIZARD_STEPS.len(),
            escape(WIZARD_STEPS[current - 1]),
            escape(token)
        );
        match current {
            1 => {
                form.push_str("<p><label for=\"MAIL_MAILER\">Mailer</label><select id=\"MAIL_MAILER\" name=\"MAIL_MAILER\">");
                for m in mail_settings::MAILERS {
                    let sel = if Some(m) == mailer { " selected" } else { "" };
                    form.push_str(&format!("<option value=\"{m}\"{sel}>{m}</option>"));
                }
                form.push_str("</select></p>");
            }
            2 => {
                for name in step_fields(2, mailer) {
                    let value = setting(values, name).unwrap_or("");
                    form.push_str(&format!(
                        "<p><label for=\"{name}\">{}</label><input id=\"{name}\" name=\"{name}\" value=\"{}\"></p>",
                        escape(label_of(name)),
                        escape(value)
                    ));
                }
            }
            3 => {
                let fields = step_fields(3, mailer);
                if fields.is_empty() {
                    form.push_str(
                        "<p class=\"muted\">This mailer needs no transport settings.</p>",
                    );
                }
                for name in fields {
                    let value = setting(values, name).unwrap_or("");
                    form.push_str(&format!(
                        "<p><label for=\"{name}\">{}</label><input id=\"{name}\" name=\"{name}\" value=\"{}\"></p>",
                        escape(label_of(name)),
                        escape(value)
                    ));
                }
            }
            4 => {
                form.push_str(&secret_table(&states, false));
                if matches!(mailer, Some("gmail" | "outlook")) {
                    let slug = mailer.unwrap_or("gmail");
                    form.push_str(&format!(
                        "<p><a href=\"{base}/oauth/{slug}/redirect\">Connect {slug}</a></p>"
                    ));
                }
                form.push_str("<p class=\"muted\">Enter any missing secret on the Mail settings screen, then reload this step.</p>");
            }
            _ => {
                form.push_str(&format!(
                    "<p class=\"muted\">Send the test email from the Mail page to finish the set-up.</p>\
                     <p><a href=\"{base}\">Open the Mail page</a></p>"
                ));
            }
        }
        if current <= 4 {
            let back = if current > 1 {
                format!(
                    "<a href=\"{base}?view=setup&amp;step={}\">Back</a> ",
                    current - 1
                )
            } else {
                String::new()
            };
            form.push_str(&format!(
                "<p>{back}<button type=\"submit\">Save and continue</button></p>"
            ));
        }
        form.push_str("</form>");
        form
    };
    format!("<h2>Setup</h2>{nav}{body}")
}

async fn connectivity_section(values: &[(String, String)]) -> String {
    let mailer = setting(values, "MAIL_MAILER").unwrap_or("");
    if mailer != "smtp" {
        return format!(
            "<h2>Connectivity</h2><p>The check says hello to an SMTP server. The mailer is <code>{}</code>; \
             send the test email from the Mail page to check an API transport.</p>",
            escape(if mailer.is_empty() { "not set" } else { mailer })
        );
    }
    let config = match smtp_config(values) {
        Ok(c) => c,
        Err(why) => return format!("<h2>Connectivity</h2><p class=\"bad\">{}</p>", escape(&why)),
    };
    let result = tokio::task::spawn_blocking(move || smtp_probe(&config))
        .await
        .unwrap_or_else(|_| Err("the check could not run".to_owned()));
    match result {
        Ok(probe) => format!(
            "<h2>Connectivity</h2><p class=\"good\">The server answered.</p><ul>\
             <li>Greeting: <code>{}</code></li><li>Encrypted: {}</li><li>STARTTLS offered: {}</li>\
             <li>AUTH mechanisms: {}</li></ul><p class=\"muted\">No login was attempted and no mail was sent.</p>",
            escape(&probe.greeting),
            if probe.encrypted { "yes" } else { "no" },
            if probe.starttls_offered { "yes" } else { "no" },
            escape(&probe.auth.join(", ")),
        ),
        Err(why) => format!(
            "<h2>Connectivity</h2><p class=\"bad\">The check failed: {}</p>",
            escape(&why)
        ),
    }
}

async fn diagnostics_section(db: &Database, values: &[(String, String)]) -> String {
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
    let mut list = String::from("<table><tr><th>Check</th><th>Result</th></tr>");
    for (ok, text) in &checks {
        list.push_str(&format!(
            "<tr><td>{}</td><td class=\"{}\">{}</td></tr>",
            escape(text),
            if *ok { "good" } else { "bad" },
            if *ok { "pass" } else { "fail" }
        ));
    }
    list.push_str("</table><p class=\"muted\">The mail is tested for real by the test email on the Mail page.</p>");
    format!("<h2>Diagnostics</h2>{list}")
}

async fn tester_section(db: &Database, token: &str) -> String {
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
                "<p>{}</p><p>Score: <strong>{score} / 100</strong> (from the local checks; no external service).</p>{}",
                escape(&sent),
                checks_table(&checks)
            )
        }
        None => String::new(),
    };
    format!(
        "<h2>Mail tester</h2><p>The test email is sent to the address you give. The score comes from the local checks: \
         SPF, DKIM and DMARC of the From domain, and the message's own headers and body.</p>\
         <form method=\"post\" action=\"{ADMIN_PATH}{MAIL_PATH}/tester\"><input type=\"hidden\" name=\"_token\" value=\"{}\">\
         <p><label for=\"to\">Address to send the test to</label><input id=\"to\" name=\"to\" type=\"email\" required></p>\
         <p><button type=\"submit\">Send and score</button></p></form>{result}",
        escape(token)
    )
}

async fn health_section(db: &Database, _values: &[(String, String)]) -> String {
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
    format!(
        "<h2>Health report</h2><h3>Sending domain</h3>{checks}\
         <h3>Mail log</h3><table><tr><th>Sent (last {n} attempts)</th><td>{sent}</td></tr>\
         <tr><th>Failed</th><td>{failed}</td></tr><tr><th>Last failure</th><td>{last}</td></tr></table>\
         <p class=\"muted\">SPF, DKIM and DMARC are looked up from this server's own DNS; no external service is used.</p>",
        checks = checks_table(&checks),
        n = rows.len(),
        last = escape(&last_failure),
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
        let block = fragment(db, &view, step, Some(&query), token.value()).await;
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
