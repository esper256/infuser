//! Typed, build-scoped definitions. Declaring an optional service never requires it.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_BYTES: usize = 32 * 1024;
pub const MAX_AWARDS: usize = 128;
pub const MAX_BESTS: usize = 32;
pub const MAX_VALUE: i64 = i32::MAX as i64;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Features {
    #[serde(
        rename = "achievements.v1",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub awards: Option<Items<Award>>,
    #[serde(rename = "bests.v1", default, skip_serializing_if = "Option::is_none")]
    pub bests: Option<Items<Best>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Items<T> {
    pub items: Vec<T>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Award {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Best {
    pub id: String,
    pub label: String,
    pub unit: String,
    pub order: Order,
    pub rules: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    Min,
    Max,
}

fn label(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

pub fn valid_id(s: &str) -> bool {
    s.len() <= 48
        && s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
}

impl Features {
    pub fn empty(&self) -> bool {
        self.awards.is_none() && self.bests.is_none()
    }
    pub fn awards(&self) -> &[Award] {
        self.awards.as_ref().map_or(&[], |v| &v.items)
    }
    pub fn bests(&self) -> &[Best] {
        self.bests.as_ref().map_or(&[], |v| &v.items)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            serde_json::to_vec(self)?.len() <= MAX_BYTES,
            "SDK definitions exceed 32 KiB"
        );
        ensure!(
            self.awards.is_none() || (1..=MAX_AWARDS).contains(&self.awards().len()),
            "declare 1–{MAX_AWARDS} awards"
        );
        ensure!(
            self.bests.is_none() || (1..=MAX_BESTS).contains(&self.bests().len()),
            "declare 1–{MAX_BESTS} bests"
        );
        let mut ids = BTreeSet::new();
        for award in self.awards() {
            ensure!(
                valid_id(&award.id) && ids.insert(&award.id),
                "invalid or duplicate achievement ID"
            );
            ensure!(
                label(&award.name, 80) && award.description.as_ref().is_none_or(|d| label(d, 256)),
                "invalid achievement name or description"
            );
            if let Some(path) = &award.icon {
                ensure!(
                    crate::portal::valid_path(path) && path.ends_with(".webp"),
                    "use a build-relative WebP achievement icon"
                );
            }
        }
        ids.clear();
        for best in self.bests() {
            ensure!(
                valid_id(&best.id) && ids.insert(&best.id),
                "invalid or duplicate best ID"
            );
            ensure!(
                label(&best.label, 80) && label(&best.unit, 32) && best.rules > 0,
                "invalid best label, unit or rules version"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk_contract::Requirement;
    use serde_json::{Value, json};
    #[test]
    fn target_resolves_without_changing_preview_builds() {
        let preview = json!({"major":1,"api_major":1,"required_capabilities":[]});
        let old: Requirement = serde_json::from_value(preview.clone()).unwrap();
        assert_eq!(serde_json::to_value(&old).unwrap(), preview);
        old.verify_host(&serde_json::Value::Null).unwrap();
        let sdk: Requirement = serde_json::from_value(json!({"target":1})).unwrap();
        assert_eq!(serde_json::to_value(sdk.preview()).unwrap(), preview);
        assert!(sdk.verify_host(&json!({})).is_err());
        sdk.verify_host(&crate::sdk_contract::target_contract(false))
            .unwrap();
        for wrong in [
            json!({}),
            json!({"major":1}),
            json!({"target":2}),
            json!({"target":1,"api_major":2}),
            json!({"target":null,"major":1,"api_major":1}),
            json!({"target":1,"features":{"unknown":{}}}),
        ] {
            assert!(
                serde_json::from_value::<Requirement>(wrong.clone()).is_err(),
                "{wrong}"
            );
        }
    }
    #[test]
    fn valid_catalog_and_invalid_ids_icons_and_limits() {
        let a = json!({"id":"forest_win","name":"Champion","icon":"awards/forest.webp"});
        let validate = |items: Value| {
            let r: Requirement = serde_json::from_value(
                json!({"target":1,"features":{"achievements.v1":{"items":items}}}),
            )
            .unwrap();
            r.validate()
        };
        validate(json!([a])).unwrap();
        for bad in [
            json!([]),
            json!([a, a]),
            json!([{"id":"x","name":"X","icon":"../x.webp"}]),
            json!([{"id":"x","name":"X","icon":"_infuser/a.webp"}]),
            json!([{"id":"x","name":"X","description":"a".repeat(257)}]),
        ] {
            assert!(validate(bad).is_err());
        }
        for id in ["", "2x", "Bad", "a/b", "a b", &"a".repeat(49)] {
            assert!(!valid_id(id));
        }
        let items: Vec<_> = (0..128)
            .map(|i| json!({"id":format!("x{i}"),"name":"X","description":"a".repeat(256)}))
            .collect();
        assert!(validate(json!(items)).is_err());
    }
}
