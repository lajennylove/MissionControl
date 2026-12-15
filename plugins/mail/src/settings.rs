//! The mail settings, read from the environment (`.env`), named as Laravel's mail config names
//! them: `MAIL_MAILER`, `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME`, `MAIL_HOST`, `MAIL_PORT`,
//! `MAIL_ENCRYPTION`, `MAIL_USERNAME`, `MAIL_PASSWORD`. The password and the Emailit key are
//! never read into the settings text: SMTP's password is read by the host from the name this
//! module gives, and Emailit's key by `emailit`.

/// The environment variable that names the mailer.
pub const MAILER: &str = "MAIL_MAILER";
/// The sender's address, when a message has none.
pub const FROM_ADDRESS: &str = "MAIL_FROM_ADDRESS";
/// The sender's name, with the address.
pub const FROM_NAME: &str = "MAIL_FROM_NAME";
/// The SMTP server's host name.
pub const HOST: &str = "MAIL_HOST";
/// The SMTP server's port.
pub const PORT: &str = "MAIL_PORT";
/// How the SMTP connection is secured.
pub const ENCRYPTION: &str = "MAIL_ENCRYPTION";
/// The SMTP account's user name.
pub const USERNAME: &str = "MAIL_USERNAME";
/// The SMTP account's password; read by the host, named here only.
pub const PASSWORD: &str = "MAIL_PASSWORD";
/// The SMTP authentication mechanism.
pub const AUTH: &str = "MAIL_AUTH";

/// A mailer the plugin can send through: SMTP, Emailit, or one of the API services.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mailer {
    /// An SMTP server.
    Smtp,
    /// Emailit's API.
    Emailit,
    /// Elastic Email.
    ElasticEmail,
    /// Mailgun.
    Mailgun,
    /// MailerSend.
    MailerSend,
    /// Mailjet.
    Mailjet,
    /// Mandrill.
    Mandrill,
    /// Postmark.
    Postmark,
    /// Resend.
    Resend,
    /// SendGrid.
    SendGrid,
    /// SendPulse.
    SendPulse,
    /// Brevo (formerly Sendinblue).
    Brevo,
    /// SMTP2GO.
    Smtp2Go,
    /// SparkPost.
    SparkPost,
    /// Gmail, through the Gmail API with OAuth.
    Gmail,
    /// Outlook, through Microsoft Graph with OAuth.
    Outlook,
}

impl Mailer {
    /// The names `MAIL_MAILER` takes (lowercase).
    pub const NAMES: [&'static str; 16] = [
        "smtp",
        "emailit",
        "elasticemail",
        "mailgun",
        "mailersend",
        "mailjet",
        "mandrill",
        "postmark",
        "resend",
        "sendgrid",
        "sendpulse",
        "brevo",
        "smtp2go",
        "sparkpost",
        "gmail",
        "outlook",
    ];

    /// The mailer a `MAIL_MAILER` name means (`sendinblue` is Brevo's old name).
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "smtp" => Self::Smtp,
            "emailit" => Self::Emailit,
            "elasticemail" => Self::ElasticEmail,
            "mailgun" => Self::Mailgun,
            "mailersend" => Self::MailerSend,
            "mailjet" => Self::Mailjet,
            "mandrill" => Self::Mandrill,
            "postmark" => Self::Postmark,
            "resend" => Self::Resend,
            "sendgrid" => Self::SendGrid,
            "sendpulse" => Self::SendPulse,
            "brevo" | "sendinblue" => Self::Brevo,
            "smtp2go" => Self::Smtp2Go,
            "sparkpost" => Self::SparkPost,
            "gmail" => Self::Gmail,
            "outlook" => Self::Outlook,
            _ => return None,
        })
    }
}

/// The SMTP connection's encryption. The names follow Laravel's `MAIL_ENCRYPTION` (MC-T49
/// owner ruling): `tls` is STARTTLS, `ssl` is TLS from the first byte (implicit TLS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    /// Plain text (`none` or `null`).
    None,
    /// STARTTLS (`tls`), the default.
    StartTls,
    /// TLS from the first byte (`ssl`), passed to the host as the WIT's `tls`.
    Ssl,
}

/// The SMTP authentication mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    /// `AUTH PLAIN`.
    Plain,
    /// `AUTH LOGIN`.
    Login,
}

/// The SMTP part of the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtpSettings {
    /// The host name; required to send.
    pub host: Option<String>,
    /// The port.
    pub port: u16,
    /// The encryption.
    pub encryption: Encryption,
    /// The user name, if the server needs one.
    pub username: Option<String>,
    /// The authentication mechanism.
    pub auth: Auth,
}

/// The sender of a message when it has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    /// The address.
    pub address: String,
    /// The name, if set.
    pub name: Option<String>,
}

/// The whole settings. `mailer` is `None` when `MAIL_MAILER` is not set: no transport is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The mailer, or `None`.
    pub mailer: Option<Mailer>,
    /// The sender of a message that has none.
    pub sender: Option<Sender>,
    /// The SMTP settings.
    pub smtp: SmtpSettings,
}

/// Reads one setting: trimmed, and absent when empty.
fn value(env: &dyn Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    env(name)
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// Reads the mailer alone, so a site with no mailer set sends nothing and the filter passes.
///
/// # Errors
///
/// `MAIL_MAILER` names a mailer this plugin does not have.
pub fn mailer(env: &dyn Fn(&str) -> Option<String>) -> Result<Option<Mailer>, String> {
    match value(env, MAILER).map(|v| v.to_ascii_lowercase()) {
        None => Ok(None),
        Some(name) => Mailer::from_name(&name)
            .map(Some)
            .ok_or_else(|| format!("{MAILER} must be one of {}", Mailer::NAMES.join(", "))),
    }
}

impl Settings {
    /// Reads the settings with the host's `env-get`.
    ///
    /// # Errors
    ///
    /// A value that is not one of the names allowed (a mailer, an encryption, an authentication
    /// mechanism) or a port that is not a number.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let mailer = mailer(env)?;
        let encryption = match value(env, ENCRYPTION).map(|v| v.to_ascii_lowercase()) {
            None => Encryption::StartTls,
            Some(v) if v == "none" || v == "null" => Encryption::None,
            Some(v) if v == "tls" => Encryption::StartTls,
            Some(v) if v == "ssl" => Encryption::Ssl,
            Some(_) => return Err(format!("{ENCRYPTION} must be tls, ssl or none")),
        };
        let port = match value(env, PORT) {
            None => match encryption {
                Encryption::None => 25,
                Encryption::StartTls => 587,
                Encryption::Ssl => 465,
            },
            Some(p) => p
                .parse::<u16>()
                .map_err(|_| format!("{PORT} must be a port number"))?,
        };
        let auth = match value(env, AUTH).map(|v| v.to_ascii_lowercase()) {
            None => Auth::Plain,
            Some(v) if v == "plain" => Auth::Plain,
            Some(v) if v == "login" => Auth::Login,
            Some(_) => return Err(format!("{AUTH} must be plain or login")),
        };
        let sender = value(env, FROM_ADDRESS).map(|address| Sender {
            address,
            name: value(env, FROM_NAME),
        });
        Ok(Self {
            mailer,
            sender,
            smtp: SmtpSettings {
                host: value(env, HOST),
                port,
                encryption,
                username: value(env, USERNAME),
                auth,
            },
        })
    }

    /// The From header's value for the sender: `Name <address>`, or the address alone. The name
    /// is quoted when it has a character that is special in an address.
    pub fn from_header(&self) -> Option<String> {
        let sender = self.sender.as_ref()?;
        Some(match &sender.name {
            None => sender.address.clone(),
            Some(name) => {
                let special = name.chars().any(|c| "()<>[]:;@\\,.\"".contains(c));
                if special {
                    let escaped = name.replace('\\', "\\\\").replace('"', "\\\"");
                    format!("\"{escaped}\" <{}>", sender.address)
                } else {
                    format!("{name} <{}>", sender.address)
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn with_no_mailer_nothing_is_active() {
        let env = env_of(&[]);
        assert_eq!(mailer(&env), Ok(None));
        assert_eq!(Settings::from_env(&env).unwrap().mailer, None);
    }

    #[test]
    fn the_mailer_names_are_smtp_and_emailit_in_any_case() {
        assert_eq!(
            mailer(&env_of(&[(MAILER, " SMTP ")])),
            Ok(Some(Mailer::Smtp))
        );
        assert_eq!(
            mailer(&env_of(&[(MAILER, "emailit")])),
            Ok(Some(Mailer::Emailit))
        );
        assert!(mailer(&env_of(&[(MAILER, "sendmail")])).is_err());
    }

    #[test]
    fn smtp_defaults_follow_the_encryption() {
        let s = Settings::from_env(&env_of(&[(HOST, "smtp.example.test")])).unwrap();
        assert_eq!(s.smtp.port, 587);
        assert_eq!(s.smtp.encryption, Encryption::StartTls);
        assert_eq!(s.smtp.auth, Auth::Plain);
        let ssl = Settings::from_env(&env_of(&[(ENCRYPTION, "ssl")])).unwrap();
        assert_eq!(ssl.smtp.port, 465);
        assert_eq!(ssl.smtp.encryption, Encryption::Ssl);
        let tls = Settings::from_env(&env_of(&[(ENCRYPTION, "tls")])).unwrap();
        assert_eq!(tls.smtp.encryption, Encryption::StartTls);
        assert_eq!(tls.smtp.port, 587);
        let plain = Settings::from_env(&env_of(&[(ENCRYPTION, "none")])).unwrap();
        assert_eq!(plain.smtp.port, 25);
    }

    #[test]
    fn a_bad_port_or_encryption_is_refused() {
        assert!(Settings::from_env(&env_of(&[(PORT, "submission")])).is_err());
        assert!(Settings::from_env(&env_of(&[(ENCRYPTION, "starttls")])).is_err());
        assert!(Settings::from_env(&env_of(&[(AUTH, "cram-md5")])).is_err());
    }

    #[test]
    fn the_from_header_quotes_a_name_with_special_characters() {
        let plain = Settings::from_env(&env_of(&[
            (FROM_ADDRESS, "noreply@example.test"),
            (FROM_NAME, "Mission Control"),
        ]))
        .unwrap();
        assert_eq!(
            plain.from_header().as_deref(),
            Some("Mission Control <noreply@example.test>")
        );
        let special = Settings::from_env(&env_of(&[
            (FROM_ADDRESS, "noreply@example.test"),
            (FROM_NAME, "Rocket, Boost"),
        ]))
        .unwrap();
        assert_eq!(
            special.from_header().as_deref(),
            Some("\"Rocket, Boost\" <noreply@example.test>")
        );
        let none = Settings::from_env(&env_of(&[])).unwrap();
        assert_eq!(none.from_header(), None);
    }
}
