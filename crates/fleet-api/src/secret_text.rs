mod shapes;

use std::collections::BTreeMap;
use std::sync::{LazyLock, OnceLock};

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::store::StoreError;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SecretText {
    #[default]
    Refuse,
    AllowedByAPerson,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shapes {
    #[serde(rename = "version")]
    _version: String,
    placeholders: Vec<Pattern>,
    shapes: Vec<Shape>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape {
    id: String,
    regex: Pattern,
    keywords: Vec<String>,
    entropy: f64,
    #[serde(default)]
    placeholders: Vec<Pattern>,
    #[serde(default)]
    required: Vec<Pattern>,
}

#[derive(Deserialize)]
#[serde(from = "String")]
struct Pattern {
    text: String,
    compiled: OnceLock<Regex>,
}

impl From<String> for Pattern {
    fn from(text: String) -> Pattern {
        Pattern {
            text,
            compiled: OnceLock::new(),
        }
    }
}

impl Pattern {
    fn regex(&self) -> &Regex {
        self.compiled
            .get_or_init(|| Regex::new(&self.text).expect("a bundled pattern compiles"))
    }
}

static SHAPES: LazyLock<Shapes> =
    LazyLock::new(|| toml::from_str(shapes::SHAPES).expect("the bundled shapes parse"));

struct Found<'a> {
    shape: &'static str,
    secret: &'a str,
}

pub fn refuse_new(
    policy: SecretText,
    subject: &str,
    new: &Value,
    stored: Option<&Value>,
) -> Result<(), StoreError> {
    if policy == SecretText::AllowedByAPerson {
        return Ok(());
    }
    match first_new(new, stored) {
        None => Ok(()),
        Some((path, shape)) => Err(StoreError::SecretText {
            at: without_tokens([subject, &path].join(" ").trim_end()),
            shape: shape.to_string(),
        }),
    }
}

fn first_new(new: &Value, stored: Option<&Value>) -> Option<(String, &'static str)> {
    let mut kept = Vec::new();
    if let Some(stored) = stored {
        strings(stored, &mut kept);
    }
    walk(new, "", &|text, near| {
        find(text, near)
            .into_iter()
            .find(|f| !kept.iter().any(|k| k.contains(f.secret)))
            .map(|f| f.shape)
    })
}

fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|v| strings(v, out)),
        Value::Object(fields) => fields.iter().for_each(|(key, v)| {
            out.push(key);
            strings(v, out);
        }),
        _ => {}
    }
}

fn walk(
    value: &Value,
    path: &str,
    check: &impl Fn(&str, &str) -> Option<&'static str>,
) -> Option<(String, &'static str)> {
    match value {
        Value::String(text) => check(text, path).map(|shape| (path.to_string(), shape)),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, v)| walk(v, &format!("{path}[{i}]"), check)),
        Value::Object(fields) => fields.iter().find_map(|(key, v)| {
            if let Some(shape) = check(key, path) {
                return Some((path.to_string(), shape));
            }
            let dot = if path.is_empty() { "" } else { "." };
            walk(v, &format!("{path}{dot}{key}"), check)
        }),
        _ => None,
    }
}

fn without_tokens(text: &str) -> String {
    hide(text, find(text, ""))
}

fn hide(text: &str, mut found: Vec<Found<'_>>) -> String {
    found.sort_by_key(|f| std::cmp::Reverse(f.secret.len()));
    found.iter().fold(text.to_string(), |kept, f| {
        kept.replace(f.secret, "[token]")
    })
}

fn find<'a>(text: &'a str, near: &str) -> Vec<Found<'a>> {
    let lower = format!("{near} {text}").to_lowercase();
    SHAPES
        .shapes
        .iter()
        .filter(|shape| shape.keywords.iter().any(|k| lower.contains(k)))
        .flat_map(|shape| {
            shape
                .regex
                .regex()
                .captures_iter(text)
                .map(|c| {
                    c.iter()
                        .skip(1)
                        .flatten()
                        .next()
                        .or_else(|| c.get(0))
                        .map_or("", |m| m.as_str())
                })
                .filter(|secret| entropy(secret) > shape.entropy)
                .filter(|secret| !is_placeholder(shape, secret))
                .filter(|secret| shape.required.iter().all(|p| p.regex().is_match(secret)))
                .map(|secret| Found {
                    shape: &shape.id,
                    secret,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn is_placeholder(shape: &Shape, secret: &str) -> bool {
    SHAPES
        .placeholders
        .iter()
        .chain(&shape.placeholders)
        .any(|p| p.regex().is_match(secret))
}

fn entropy(text: &str) -> f64 {
    let mut counts: BTreeMap<char, f64> = BTreeMap::new();
    for c in text.chars() {
        *counts.entry(c).or_default() += 1.0;
    }
    let total: f64 = counts.values().sum();
    counts
        .values()
        .map(|n| n / total)
        .map(|share| -share * share.log2())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn token(prefix: &str) -> String {
        format!("{prefix}k3Vd9QzL1xRt7YbN5cWm2HsJ8fGp4AeU6oTi")
    }

    fn shape_of(text: &str) -> Option<&'static str> {
        first_new(&json!(text), None).map(|(_, shape)| shape)
    }

    #[test]
    fn every_bundled_pattern_compiles_and_has_a_keyword() {
        for shape in &SHAPES.shapes {
            assert!(!shape.keywords.is_empty(), "{}", shape.id);
            for pattern in [&shape.regex]
                .into_iter()
                .chain(&shape.placeholders)
                .chain(&shape.required)
            {
                if let Err(e) = Regex::new(&pattern.text) {
                    panic!("{}: {e}", shape.id);
                }
            }
        }
        for pattern in &SHAPES.placeholders {
            assert!(Regex::new(&pattern.text).is_ok(), "{}", pattern.text);
        }
    }

    #[test]
    fn a_token_is_found_in_prose_code_and_urls() {
        let github = token("ghp_");
        for text in [
            format!("Use {github}, then push."),
            format!("curl -H \"Authorization: Bearer {github}\""),
            format!("https://x:{github}@github.com/acme/shop.git"),
            format!("GH_TOKEN={github}"),
        ] {
            assert_eq!(shape_of(&text), Some("github-pat"), "{text}");
        }
        let anthropic = format!("sk-ant-{}-{}AA", "api03", "aB3_xY7-kQ".repeat(10));
        let anthropic = format!("{}AA", &anthropic[..13 + 93]);
        assert_eq!(
            shape_of(&format!("the key {anthropic}, please")),
            Some("anthropic-api-key")
        );
    }

    #[test]
    fn a_shape_that_requires_digits_finds_a_token_with_them_and_no_identifier() {
        let supabase = format!("sbp_{}", "3f9a1c7e5b2d8046af13".repeat(2));
        assert_eq!(shape_of(&supabase), Some("supabase-management-token"));
        let unkey = format!("unkey_{}", "k3Vd9QzL1xRt7YbN5cWm2HsJ");
        assert_eq!(shape_of(&unkey), Some("unkey-root-key.1"));
        assert_eq!(shape_of("tss_load_segment_descriptor_table"), None);
    }

    #[test]
    fn a_token_is_found_beside_letters_that_are_not_ascii() {
        let aws = format!("AKIA{}", "Q3XZ7LMN2RTV5WYB");
        assert_eq!(
            shape_of(&format!("使用{aws}です")),
            Some("aws-access-token")
        );
    }

    #[test]
    fn a_token_is_found_without_the_name_of_its_service() {
        let letters = "k3Vd9QzL1xRt7YbN5cWm2HsJ8fGp4AeU6oTiZq8Rw2Xy";
        for (text, shape) in [
            (
                format!("ion_{}", &letters[..42]),
                "ionic-personal-access-token",
            ),
            (
                format!(
                    "re_{}_{}",
                    letters[8..16].replace('1', "2"),
                    "k3Vd9QzLxRt7YbN5cWm2HsJ8"
                ),
                "resend-api-key.1",
            ),
            (
                format!("sig_{}", &letters[..28]),
                "upstash-qstash-signing-key.1",
            ),
            (
                format!("SK{}", "3f9a1c7e5b2d8046".repeat(2)),
                "twilio-api-key",
            ),
        ] {
            assert_eq!(shape_of(&text), Some(shape), "{shape}");
        }
    }

    #[test]
    fn the_name_of_a_variable_tells_an_old_vault_token_from_code() {
        let token = format!("s.{}", "k3Vd9QzL1xRt7YbN5cWm2HsJ");
        assert_eq!(shape_of(&token), None);
        let found = first_new(&json!({"env": {"VAULT_TOKEN": token}}), None);
        assert_eq!(
            found,
            Some(("env.VAULT_TOKEN".to_string(), "vault-service-token"))
        );
    }

    #[test]
    fn a_refusal_repeats_no_token_that_is_stored_in_a_key_or_a_name() {
        let old = token("ghp_");
        let stored = json!({"env": {old.clone(): "x"}});
        let new = json!({"env": {old.clone(): token("gho_")}});
        let subject = format!("Task/{old}");
        let refused = refuse_new(SecretText::Refuse, &subject, &new, Some(&stored));
        let said = refused.unwrap_err().to_string();
        assert!(said.contains("github-oauth"), "{said}");
        assert!(!said.contains(&old), "{said}");
    }

    #[test]
    fn a_refusal_hides_a_stored_token_that_only_its_surroundings_give_away() {
        let old = format!("s.{}", "k3Vd9QzL1xRt7YbN5cWm2HsJ");
        for (subject, stored, new) in [
            (
                "Task/t",
                json!({"vault": {old.clone(): "x"}}),
                json!({"vault": {old.clone(): token("gho_")}}),
            ),
            (
                "Task/t",
                json!({old.clone(): {"VAULT_TOKEN": "x"}}),
                json!({old.clone(): {"VAULT_TOKEN": token("gho_")}}),
            ),
            (
                "Task/vault",
                json!({old.clone(): "x"}),
                json!({old.clone(): token("gho_")}),
            ),
        ] {
            let refused = refuse_new(SecretText::Refuse, subject, &new, Some(&stored));
            let said = refused.unwrap_err().to_string();
            assert!(said.contains("github-oauth"), "{said}");
            assert!(!said.contains(&old), "{said}");
        }
    }

    #[test]
    fn hiding_a_token_leaves_no_part_of_a_longer_one_that_holds_it() {
        let long = token("ghp_");
        let short = &long[..20];
        let found = vec![
            Found {
                shape: "short",
                secret: short,
            },
            Found {
                shape: "long",
                secret: &long,
            },
        ];
        assert_eq!(hide(&long, found), "[token]");
    }

    #[test]
    fn the_tokens_of_a_github_sign_in_are_found() {
        let renewal = format!("{}{}", token("ghr_"), "Zq8".repeat(13));
        for (text, shape) in [
            (token("ghu_"), "github-app-token"),
            (token("ghr_"), "github-refresh-token"),
            (renewal, "github-refresh-token"),
        ] {
            assert_eq!(shape_of(&format!("Use {text}.")), Some(shape));
        }
    }

    #[test]
    fn both_forms_of_a_github_app_token_are_found() {
        let jwt = format!("eyJ{0}.eyJ{0}.{0}", "hbGciOiJSUzI1NiIsInR5cCI6");
        assert_eq!(shape_of(&token("ghs_")), Some("github-app-token"));
        assert_eq!(
            shape_of(&format!("ghs_1234567_{jwt}")),
            Some("github-app-stateless-token")
        );
    }

    #[test]
    fn placeholders_are_not_tokens() {
        for text in [
            format!("ghp_{}", "x".repeat(36)),
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789".to_string(),
            "AKIAIOSFODNN7EXAMPLE".to_string(),
            "ghp_<your token>".to_string(),
        ] {
            assert_eq!(shape_of(&text), None, "{text}");
        }
    }

    #[test]
    fn a_token_that_is_already_stored_is_not_new() {
        let old = json!({"brief": format!("Use {}.", token("ghp_"))});
        let edited = json!({"brief": format!("Now use {}.", token("ghp_"))});
        let added = json!({"brief": format!("Use {} and {}.", token("ghp_"), token("gho_"))});
        assert_eq!(first_new(&edited, Some(&old)), None);
        assert_eq!(
            first_new(&added, Some(&old)),
            Some(("brief".to_string(), "github-oauth"))
        );
    }

    #[test]
    fn a_token_used_as_a_key_is_not_repeated_in_the_path() {
        let found = first_new(&json!({"env": {token("ghp_"): "x"}}), None);
        assert_eq!(found, Some(("env".to_string(), "github-pat")));
    }
}
