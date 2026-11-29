//! The SMTP transport's call to the host's `smtp-send` import: the server and account from the
//! settings, and the message as JSON. The password is never in the call: only the name of the
//! variable that holds it (`MAIL_PASSWORD`), which the host reads (MC-T49).

use crate::settings::{Auth, Encryption, PASSWORD, SmtpSettings};

/// The SMTP host's `smtp-send` call, as this module describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// The host name.
    pub host: String,
    /// The port.
    pub port: u16,
    /// The encryption.
    pub encryption: Encryption,
    /// The user name, if any.
    pub username: Option<String>,
    /// The variable the host reads the password from; set only with a user name.
    pub password_env: Option<String>,
    /// The mechanism.
    pub auth: Auth,
    /// The message, as the mail transport's JSON.
    pub message_json: String,
}

/// Builds the call for `message_json` from the SMTP settings.
///
/// # Errors
///
/// The SMTP host is not set.
pub fn call(settings: &SmtpSettings, message_json: &str) -> Result<Call, String> {
    let host = settings
        .host
        .clone()
        .ok_or_else(|| "SMTP is not configured: set MAIL_HOST on the Mail settings screen".to_owned())?;
    Ok(Call {
        host,
        port: settings.port,
        encryption: settings.encryption,
        username: settings.username.clone(),
        password_env: settings.username.as_ref().map(|_| PASSWORD.to_owned()),
        auth: settings.auth,
        message_json: message_json.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(username: Option<&str>) -> SmtpSettings {
        SmtpSettings {
            host: Some("smtp.example.test".into()),
            port: 587,
            encryption: Encryption::StartTls,
            username: username.map(str::to_owned),
            auth: Auth::Login,
        }
    }

    #[test]
    fn the_call_names_the_password_variable_only_with_a_user() {
        let with = call(&settings(Some("ada")), "{}").unwrap();
        assert_eq!(with.password_env.as_deref(), Some("MAIL_PASSWORD"));
        assert_eq!(with.username.as_deref(), Some("ada"));
        assert_eq!(with.port, 587);
        assert_eq!(with.auth, Auth::Login);
        let without = call(&settings(None), "{}").unwrap();
        assert_eq!(without.password_env, None);
    }

    #[test]
    fn a_missing_host_is_an_error_naming_the_setting() {
        let mut s = settings(None);
        s.host = None;
        let error = call(&s, "{}").unwrap_err();
        assert!(error.contains("MAIL_HOST"), "{error}");
    }
}
