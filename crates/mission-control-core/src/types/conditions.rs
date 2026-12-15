//! Conditional logic of a field, as ACF's `conditional_logic` (MC-T09, gap 8): a field shows, and
//! is saved, only when its logic holds. The logic is stored in the field's settings as ACF writes
//! it: a list of rule groups (OR), each a list of rules (AND), each rule naming the controlling
//! field by its key with an operator (`==` or `!=`) and a value.
//!
//! A value is compared as text: a boolean as ACF's `1` and `0`, a number as written. A rule whose
//! controlling field has no value compares the empty text. A field with no logic always holds.

use serde_json::Value;

use super::definition::FieldDef;

/// The settings key ACF stores a field's conditional logic under.
pub const CONDITIONAL_LOGIC: &str = "conditional_logic";

/// One rule: the controlling field's key, the operator and the value it is compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The controlling field's key, `field_…`.
    pub field: String,
    /// `==` or `!=`; any other operator never holds.
    pub operator: String,
    /// The value compared with, as text.
    pub value: String,
}

/// The rule groups of `def`: an OR of ANDs, as ACF stores them. Empty when the field has no logic.
pub fn logic_of(def: &FieldDef) -> Vec<Vec<Rule>> {
    let Some(Value::Array(groups)) = def.settings.get(CONDITIONAL_LOGIC) else {
        return Vec::new();
    };
    groups
        .iter()
        .filter_map(|group| {
            let rules: Vec<Rule> = group.as_array()?.iter().filter_map(rule_of).collect();
            (!rules.is_empty()).then_some(rules)
        })
        .collect()
}

/// The rule an ACF rule object is, or `None` when it names no field.
fn rule_of(rule: &Value) -> Option<Rule> {
    let text = |key: &str| rule.get(key).map(text_of);
    Some(Rule {
        field: text("field").filter(|f| !f.is_empty())?,
        operator: text("operator").unwrap_or_default(),
        value: text("value").unwrap_or_default(),
    })
}

/// Whether the logic of `def` holds, reading each controlling field's value with `value_of`
/// (the value by the controlling field's key, as text; `None` when the form has none).
pub fn holds(def: &FieldDef, value_of: impl Fn(&str) -> Option<String>) -> bool {
    let groups = logic_of(def);
    if groups.is_empty() {
        return true;
    }
    groups.iter().any(|group| {
        group.iter().all(|rule| {
            let actual = value_of(&rule.field).unwrap_or_default();
            match rule.operator.as_str() {
                "==" => actual == rule.value,
                "!=" => actual != rule.value,
                _ => false,
            }
        })
    })
}

/// A value as the text a rule compares: a boolean as `1` or `0` (ACF's true/false values).
pub fn text_of(value: &Value) -> String {
    match value {
        Value::Bool(true) => "1".to_owned(),
        Value::Bool(false) => "0".to_owned(),
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use ignite_core::FieldKindDef;
    use serde_json::json;

    use super::*;

    /// A text field `code` whose logic is `logic` (ACF's shape).
    fn with_logic(logic: Value) -> FieldDef {
        let mut def = FieldDef::new("field_code", "code", "Code", FieldKindDef::Text);
        def.settings.insert(CONDITIONAL_LOGIC.to_owned(), logic);
        def
    }

    #[test]
    fn a_field_without_logic_always_holds() {
        let def = FieldDef::new("field_code", "code", "Code", FieldKindDef::Text);
        assert!(logic_of(&def).is_empty());
        assert!(holds(&def, |_| None));
    }

    #[test]
    fn a_rule_compares_the_controlling_field_with_its_value() {
        let def = with_logic(json!([[{"field": "field_tier", "operator": "==", "value": "gold"}]]));
        assert_eq!(
            logic_of(&def),
            vec![vec![Rule {
                field: "field_tier".into(),
                operator: "==".into(),
                value: "gold".into(),
            }]]
        );
        assert!(holds(&def, |key| (key == "field_tier").then(|| "gold".to_owned())));
        assert!(!holds(&def, |key| (key == "field_tier")
            .then(|| "silver".to_owned())));
        assert!(!holds(&def, |_| None));

        let not = with_logic(json!([[{"field": "field_tier", "operator": "!=", "value": "gold"}]]));
        assert!(holds(&not, |_| Some("silver".to_owned())));
        assert!(!holds(&not, |_| Some("gold".to_owned())));
    }

    #[test]
    fn groups_are_or_and_rules_within_a_group_are_and() {
        let def = with_logic(json!([
            [
                {"field": "field_tier", "operator": "==", "value": "gold"},
                {"field": "field_open", "operator": "==", "value": "1"}
            ],
            [{"field": "field_tier", "operator": "==", "value": "platinum"}]
        ]));
        let values = |tier: &'static str, open: &'static str| {
            move |key: &str| match key {
                "field_tier" => Some(tier.to_owned()),
                "field_open" => Some(open.to_owned()),
                _ => None,
            }
        };
        assert!(holds(&def, values("gold", "1")));
        assert!(!holds(&def, values("gold", "0")));
        assert!(holds(&def, values("platinum", "0")));
        assert!(!holds(&def, values("silver", "1")));
    }

    #[test]
    fn an_unknown_operator_never_holds() {
        let def =
            with_logic(json!([[{"field": "field_tier", "operator": "contains", "value": "g"}]]));
        assert!(!holds(&def, |_| Some("gold".to_owned())));
    }

    #[test]
    fn a_boolean_value_compares_as_acf_writes_it() {
        assert_eq!(text_of(&json!(true)), "1");
        assert_eq!(text_of(&json!(false)), "0");
        assert_eq!(text_of(&json!(null)), "");
        assert_eq!(text_of(&json!(12)), "12");
    }
}
