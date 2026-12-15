//! The limits of an admin form's fields that Ignite's own checks do not know (A3, plan
//! Workstream A): the length of a value the database stores in a sized column, and the range of
//! a whole number stored in an `INT`. Without them a value past the limit reached the database,
//! and the save answered with Ignite's "Something went wrong" page.
//!
//! Each screen's data layer runs [`refusals`] in `RuntimeData::validate_form`, which Ignite calls
//! beside its own field checks (required, whole numbers, choice membership, email, URL and date):
//! a refused value comes back with 422, the typed values, and its message under its field, as
//! Laravel's `max` and `between` rules answer. Nothing is saved. The same limits are the
//! form's HTML constraints (`maxlength`, `min`, `max`, see [`attributes`]): the admin's form view
//! adds them, by the screen's slug ([`rules_for`]), and the browser checks them first.
//!
//! The settings screens keep their own checks (`settings::field_refusals`), which also cover
//! timezones and the screens' choices.

use std::collections::HashMap;
use std::sync::{LazyLock, PoisonError, RwLock};

use ignite_core::{FieldErrors, FormInput};

/// The smallest and the largest value of an `INT` column, such as `menu_order`.
pub const INT_RANGE: (i64, i64) = (i32::MIN as i64, i32::MAX as i64);

/// What a field's value must keep to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// At most this many characters (`maxlength`, Laravel's `max` on a string).
    Chars(usize),
    /// A whole number from the first value to the second (`min` and `max`, Laravel's
    /// `between` on a number). A value that is not a whole number is left to Ignite's check.
    Between(i64, i64),
}

/// One field's limit on a screen's form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldRule {
    /// The field's name on the form.
    pub field: &'static str,
    /// The field's label, as the message names it.
    pub label: &'static str,
    /// The limit.
    pub limit: Limit,
    /// The message of a refused value, when the screen has its own (WordPress's); `None` is
    /// Laravel's message for the limit.
    pub message: Option<&'static str>,
}

impl FieldRule {
    /// A field of at most `max` characters.
    pub const fn chars(field: &'static str, label: &'static str, max: usize) -> Self {
        Self {
            field,
            label,
            limit: Limit::Chars(max),
            message: None,
        }
    }

    /// A whole number from `min` to `max`.
    pub const fn between(field: &'static str, label: &'static str, min: i64, max: i64) -> Self {
        Self {
            field,
            label,
            limit: Limit::Between(min, max),
            message: None,
        }
    }

    /// The rule, refused with `message`.
    pub const fn with_message(mut self, message: &'static str) -> Self {
        self.message = Some(message);
        self
    }

    /// The message of a value the rule refuses.
    pub fn refusal(&self) -> String {
        if let Some(message) = self.message {
            return message.to_owned();
        }
        match self.limit {
            Limit::Chars(max) => format!(
                "The {} field must not be greater than {max} characters.",
                self.label
            ),
            Limit::Between(min, max) => {
                format!("The {} field must be between {min} and {max}.", self.label)
            }
        }
    }

    /// Whether `value`, as the form sent it, keeps to the rule. A blank value does: whether it
    /// may be blank is the field's required check.
    pub fn accepts(&self, value: &str) -> bool {
        match self.limit {
            Limit::Chars(max) => value.chars().count() <= max,
            Limit::Between(min, max) => {
                let value = value.trim();
                if value.is_empty() {
                    return true;
                }
                match value.parse::<i64>() {
                    Ok(number) => (min..=max).contains(&number),
                    // Not a whole number, or past `i64`: Ignite's own check names it, unless it
                    // is a whole number too large for `i64`.
                    Err(_) => !is_whole_number(value),
                }
            }
        }
    }

    /// The HTML attributes of the rule, each with a leading space.
    pub fn html(&self) -> String {
        match self.limit {
            Limit::Chars(max) => format!(" maxlength=\"{max}\""),
            Limit::Between(min, max) => format!(" min=\"{min}\" max=\"{max}\""),
        }
    }
}

/// Whether `value` is written as a whole number (an optional sign, then digits).
fn is_whole_number(value: &str) -> bool {
    let digits = value.strip_prefix(['-', '+']).unwrap_or(value);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

/// The message of each field of `form` that `rules` refuse, by field name. A field the form did
/// not send is not checked.
pub fn refusals(rules: &[FieldRule], form: &FormInput) -> FieldErrors {
    let mut errors = FieldErrors::new();
    for rule in rules {
        if !form.has(rule.field) {
            continue;
        }
        let value = form.get(rule.field).unwrap_or_default();
        if !rule.accepts(value) {
            errors
                .entry(rule.field.to_owned())
                .or_insert_with(|| rule.refusal());
        }
    }
    errors
}

/// The HTML attributes of each field `rules` limit, by field name.
pub fn attributes(rules: &[FieldRule]) -> Vec<(&'static str, String)> {
    rules.iter().map(|rule| (rule.field, rule.html())).collect()
}

/// The rules of each screen, by its slug.
static RULES: LazyLock<RwLock<HashMap<String, Vec<FieldRule>>>> = LazyLock::new(Default::default);

/// Records the rules of the screen `slug`, for its form's HTML constraints ([`rules_for`]). The
/// screen's data layer checks the same rules on save.
pub fn register_rules(slug: &str, rules: &[FieldRule]) {
    RULES
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(slug.to_owned(), rules.to_vec());
}

/// The rules recorded for the screen `slug` (none when it has none).
pub fn rules_for(slug: &str) -> Vec<FieldRule> {
    RULES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(slug)
        .cloned()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(fields: &[(&str, &str)]) -> FormInput {
        FormInput::new(
            fields
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    const RULES: [FieldRule; 3] = [
        FieldRule::chars("password", "Password", 5),
        FieldRule::between("menu_order", "Order", INT_RANGE.0, INT_RANGE.1),
        FieldRule::chars("name", "Username", 3).with_message("Too long."),
    ];

    #[test]
    fn a_value_past_its_limit_is_refused_with_its_message() {
        let refused = refusals(
            &RULES,
            &form(&[
                ("password", "123456"),
                ("menu_order", "99999999999"),
                ("name", "abcd"),
            ]),
        );
        assert_eq!(
            refused.get("password").map(String::as_str),
            Some("The Password field must not be greater than 5 characters.")
        );
        assert_eq!(
            refused.get("menu_order").map(String::as_str),
            Some("The Order field must be between -2147483648 and 2147483647.")
        );
        assert_eq!(refused.get("name").map(String::as_str), Some("Too long."));
        // A number past `i64` is past the range too.
        let huge = refusals(&RULES, &form(&[("menu_order", "-99999999999999999999999")]));
        assert!(huge.contains_key("menu_order"), "{huge:?}");
    }

    #[test]
    fn values_within_their_limits_blank_ones_and_missing_ones_pass() {
        assert!(
            refusals(
                &RULES,
                &form(&[("password", "12345"), ("menu_order", "-3"), ("name", "")]),
            )
            .is_empty()
        );
        assert!(refusals(&RULES, &form(&[])).is_empty());
        // Not a number: Ignite's own check answers it.
        assert!(refusals(&RULES, &form(&[("menu_order", "2.5")])).is_empty());
        // Characters, not bytes.
        assert!(refusals(&RULES, &form(&[("password", "ééééé")])).is_empty());
    }

    #[test]
    fn the_rules_are_the_form_s_html_constraints() {
        assert_eq!(
            attributes(&RULES),
            vec![
                ("password", " maxlength=\"5\"".to_owned()),
                (
                    "menu_order",
                    " min=\"-2147483648\" max=\"2147483647\"".to_owned()
                ),
                ("name", " maxlength=\"3\"".to_owned()),
            ]
        );
        register_rules("a3-test-screen", &RULES);
        assert_eq!(rules_for("a3-test-screen"), RULES.to_vec());
        assert!(rules_for("a3-no-screen").is_empty());
    }
}
