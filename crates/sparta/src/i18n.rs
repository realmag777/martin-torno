//! Interface texts. One dictionary per language, `ui/es.json` and
//! `ui/en.json`, embedded into the exe; the code only knows the keys.
//! Spanish is the base language: a key missing in another language falls
//! back to it. A file `es.json` or `en.json` placed next to the exe overrides
//! individual keys, so a wording can be corrected on site without rebuilding.
//!
//! The language chosen in the settings screen is kept in the database
//! (`meta.ui_language`) and can be switched while the program runs.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::Connection;
use serde_json::{json, Map, Value};

use crate::web::Ui;

/// Language codes in menu order. The first one is the base language.
const LANGUAGES: [&str; 2] = ["es", "en"];

/// Key of the `meta` table that keeps the chosen language.
pub const META_KEY: &str = "ui_language";

#[derive(Debug)]
struct Language {
    code: &'static str,
    entries: Map<String, Value>,
}

#[derive(Debug)]
pub struct Dict {
    languages: Vec<Language>,
    /// Index of the active language in `languages`.
    current: AtomicUsize,
}

fn parse_map(bytes: &[u8]) -> Result<Map<String, Value>, serde_json::Error> {
    let text = String::from_utf8_lossy(bytes);
    serde_json::from_str::<Map<String, Value>>(text.trim_start_matches('\u{feff}'))
}

impl Dict {
    pub fn load(base_dir: &Path) -> Dict {
        let languages = LANGUAGES
            .iter()
            .map(|code| {
                let file_name = format!("{code}.json");
                let mut entries = Ui::get(&file_name)
                    .and_then(|file| parse_map(&file.data).ok())
                    .unwrap_or_default();
                if let Ok(bytes) = fs::read(base_dir.join(&file_name)) {
                    match parse_map(&bytes) {
                        Ok(overrides) => entries.extend(overrides),
                        Err(err) => log::warn!("{file_name} next to the exe is ignored: {err}"),
                    }
                }
                Language { code, entries }
            })
            .collect();
        Dict {
            languages,
            current: AtomicUsize::new(0),
        }
    }

    fn active(&self) -> &Language {
        let index = self.current.load(Ordering::Relaxed);
        self.languages.get(index).unwrap_or(&self.languages[0])
    }

    /// Code of the active language, for example `es`.
    pub fn language(&self) -> &'static str {
        self.active().code
    }

    /// Switch the active language. Returns `false` for an unknown code and
    /// changes nothing.
    pub fn set_language(&self, code: &str) -> bool {
        match self.languages.iter().position(|l| l.code.eq_ignore_ascii_case(code.trim())) {
            Some(index) => {
                self.current.store(index, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    /// Apply the language saved in the database, if there is one.
    pub fn apply_saved(&self, conn: &Connection) {
        match crate::db::meta_get(conn, META_KEY) {
            Ok(Some(code)) => {
                if !self.set_language(&code) {
                    log::warn!("saved interface language {code:?} is unknown; Spanish is used");
                }
            }
            Ok(None) => {}
            Err(err) => log::warn!("cannot read the saved interface language: {err}"),
        }
    }

    /// Languages for the settings screen: code and the name in that language.
    pub fn languages(&self) -> Value {
        Value::Array(
            self.languages
                .iter()
                .map(|l| {
                    let name = l.entries.get("lang.name").and_then(Value::as_str).unwrap_or(l.code);
                    json!({ "code": l.code, "name": name })
                })
                .collect(),
        )
    }

    fn lookup(&self, key: &str) -> Option<&str> {
        self.active()
            .entries
            .get(key)
            .and_then(Value::as_str)
            .or_else(|| self.languages[0].entries.get(key).and_then(Value::as_str))
    }

    /// Text for a key; the key itself when it is missing, so a gap is visible.
    pub fn t(&self, key: &str) -> String {
        self.lookup(key).unwrap_or(key).to_string()
    }

    /// Text with `{name}` placeholders replaced.
    pub fn tf(&self, key: &str, args: &[(&str, &str)]) -> String {
        let mut text = self.t(key);
        for (name, value) in args {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text
    }

    /// The active dictionary with the gaps filled from the base language.
    pub fn as_json(&self) -> Value {
        let mut merged = self.languages[0].entries.clone();
        for (key, value) in &self.active().entries {
            merged.insert(key.clone(), value.clone());
        }
        Value::Object(merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict() -> Dict {
        Dict::load(Path::new("no-such-folder"))
    }

    #[test]
    fn spanish_is_the_default_and_languages_can_be_switched() {
        let d = dict();
        assert_eq!(d.language(), "es");
        assert_eq!(d.t("app.save"), "Guardar");
        assert!(d.set_language("EN"));
        assert_eq!(d.language(), "en");
        assert_eq!(d.t("app.save"), "Save");
        // An unknown code changes nothing.
        assert!(!d.set_language("xx"));
        assert_eq!(d.language(), "en");
        assert!(d.set_language("es"));
        assert_eq!(d.t("app.save"), "Guardar");
    }

    #[test]
    fn missing_keys_fall_back_to_spanish_and_then_to_the_key() {
        let mut d = dict();
        d.languages[1].entries.remove("app.save");
        d.set_language("en");
        assert_eq!(d.t("app.save"), "Guardar");
        assert_eq!(d.as_json()["app.save"], "Guardar");
        assert_eq!(d.t("no.such.key"), "no.such.key");
    }

    #[test]
    fn every_language_has_every_key_and_the_same_placeholders() {
        let d = dict();
        let placeholders = |text: &str| -> Vec<String> {
            let mut found: Vec<String> = text
                .split('{')
                .skip(1)
                .filter_map(|part| part.split_once('}').map(|(name, _)| name.to_string()))
                .collect();
            found.sort();
            found
        };
        let base = &d.languages[0];
        assert!(base.entries.len() > 300, "the Spanish dictionary did not load");
        for other in &d.languages[1..] {
            for (key, value) in &base.entries {
                let translated = other
                    .entries
                    .get(key)
                    .unwrap_or_else(|| panic!("{}.json has no key {key}", other.code));
                assert_eq!(
                    placeholders(value.as_str().unwrap_or("")),
                    placeholders(translated.as_str().unwrap_or("")),
                    "placeholders differ in {}.json for {key}",
                    other.code
                );
            }
            for key in other.entries.keys() {
                assert!(base.entries.contains_key(key), "{}.json has an extra key {key}", other.code);
            }
        }
    }

    #[test]
    fn language_names_are_listed_in_their_own_language() {
        let list = dict().languages();
        assert_eq!(list[0]["code"], "es");
        assert_eq!(list[0]["name"], "Español");
        assert_eq!(list[1]["code"], "en");
        assert_eq!(list[1]["name"], "English");
    }
}
