use crate::ai;
use crate::db;
use crate::refresh;
use crate::scoring;
use rusqlite::Connection;
use std::collections::HashMap;

#[derive(Clone, PartialEq, Debug)]
pub struct InterestRow {
    pub topic: String,
    pub weight: String,
}

/// One provider's own configuration. Each provider has a separate key, model
/// and base URL, so switching providers never reuses another provider's key.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ProviderConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct SettingsForm {
    pub preset: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub translate_model: String,
    pub threshold: String,
    pub interests: Vec<InterestRow>,
    pub save_status: Option<String>,
    pub test_status: Option<String>,
    pub test_busy: bool,
    /// In-memory copy of every provider config, so switching providers keeps
    /// unsaved edits separate too.
    pub drafts: HashMap<String, ProviderConfig>,
    pub legacy_unassigned: bool,
    pub legacy_assign: bool,
}

impl Default for SettingsForm {
    fn default() -> Self {
        SettingsForm {
            preset: "groq".to_string(),
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            translate_model: String::new(),
            threshold: "7".to_string(),
            interests: Vec::new(),
            save_status: None,
            test_status: None,
            test_busy: false,
            drafts: HashMap::new(),
            legacy_unassigned: false,
            legacy_assign: false,
        }
    }
}

pub fn preset_defaults(id: &str) -> Option<(&'static str, &'static str)> {
    ai::PRESETS
        .iter()
        .find(|p| p.id == id)
        .map(|p| (p.base_url, p.model))
}

/// Stable key for one field of one provider's configuration.
pub fn provider_key(id: &str, field: &str) -> String {
    format!("ai_provider.{id}.{field}")
}

fn scoped_or_default(conn: &Connection, id: &str) -> ProviderConfig {
    let key = db::setting_get(conn, &provider_key(id, "api_key"))
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut base = db::setting_get(conn, &provider_key(id, "base_url"))
        .ok()
        .flatten()
        .unwrap_or_default();
    let mut model = db::setting_get(conn, &provider_key(id, "model"))
        .ok()
        .flatten()
        .unwrap_or_default();
    if let Some((d_base, d_model)) = preset_defaults(id) {
        if base.trim().is_empty() {
            base = d_base.to_string();
        }
        if model.trim().is_empty() {
            model = d_model.to_string();
        }
    }
    ProviderConfig {
        base_url: base,
        model,
        api_key: key,
    }
}

pub fn load_provider(conn: &Connection, id: &str) -> ProviderConfig {
    scoped_or_default(conn, id)
}

/// Save one provider's configuration only. Other providers are not touched.
pub fn save_provider(conn: &Connection, id: &str, cfg: &ProviderConfig) -> Result<(), String> {
    db::setting_set(conn, &provider_key(id, "base_url"), cfg.base_url.trim())?;
    db::setting_set(conn, &provider_key(id, "model"), cfg.model.trim())?;
    db::setting_set(conn, &provider_key(id, "api_key"), cfg.api_key.trim())?;
    Ok(())
}

/// The active provider id from settings, defaulting to Groq when unknown.
pub fn active_provider(conn: &Connection) -> String {
    let preset = db::setting_get(conn, "ai_preset")
        .ok()
        .flatten()
        .unwrap_or_default()
        .trim()
        .to_string();
    if ai::PRESETS.iter().any(|p| p.id == preset) {
        preset
    } else {
        "groq".to_string()
    }
}

/// Resolve the active provider configuration. Never falls back to the legacy
/// global key or to another provider's key.
pub fn resolve_ai_config(
    conn: &Connection,
    model_override: Option<&str>,
) -> Result<ai::AiConfig, ai::AiError> {
    let id = active_provider(conn);
    let mut cfg = load_provider(conn, &id);
    if let Some(alt) = model_override {
        let alt = alt.trim();
        if !alt.is_empty() {
            cfg.model = alt.to_string();
        }
    }
    if cfg.base_url.trim().is_empty() || cfg.model.trim().is_empty() || cfg.api_key.trim().is_empty()
    {
        return Err(ai::AiError::NotConfigured);
    }
    Ok(ai::AiConfig {
        base_url: cfg.base_url,
        model: cfg.model,
        api_key: cfg.api_key,
    })
}

/// Mask a saved key so only the last four characters stay visible.
pub fn key_mask(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let count = key.chars().count();
    let tail: String = key.chars().skip(count.saturating_sub(4)).collect();
    Some(format!("••••{tail}"))
}

pub fn saved_key_mask_for(conn: &Connection, id: &str) -> Option<String> {
    let key = db::setting_get(conn, &provider_key(id, "api_key"))
        .ok()
        .flatten()
        .unwrap_or_default();
    key_mask(&key)
}

/// The old single key, if migration could not assign it to a provider.
pub fn legacy_unassigned_key(conn: &Connection) -> Option<String> {
    let flag = db::meta_get(conn, "legacy_key_unassigned")
        .ok()
        .flatten()
        .unwrap_or_default();
    if flag != "1" {
        return None;
    }
    let key = db::setting_get(conn, "ai_api_key")
        .ok()
        .flatten()
        .unwrap_or_default();
    let key = key.trim().to_string();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

pub fn load_form_from(conn: &Connection) -> SettingsForm {
    let preset = active_provider(conn);
    let mut drafts: HashMap<String, ProviderConfig> = HashMap::new();
    for p in ai::PRESETS.iter() {
        drafts.insert(p.id.to_string(), load_provider(conn, p.id));
    }
    let current = drafts
        .get(&preset)
        .cloned()
        .unwrap_or_else(|| load_provider(conn, &preset));
    let translate_model = db::setting_get(conn, "ai_translate_model")
        .ok()
        .flatten()
        .unwrap_or_default();
    let thr = db::setting_get(conn, "interest_threshold")
        .ok()
        .flatten()
        .unwrap_or_default();
    let threshold = if thr.trim().is_empty() {
        "7".to_string()
    } else {
        thr
    };
    let interests = scoring::load_interests_from(conn)
        .into_iter()
        .map(|i| InterestRow {
            topic: i.topic,
            weight: format!("{:.1}", i.weight),
        })
        .collect();
    SettingsForm {
        preset,
        base_url: current.base_url,
        model: current.model,
        api_key: current.api_key,
        translate_model,
        threshold,
        interests,
        save_status: None,
        test_status: None,
        test_busy: false,
        drafts,
        legacy_unassigned: legacy_unassigned_key(conn).is_some(),
        legacy_assign: false,
    }
}

impl SettingsForm {
    pub fn load() -> Self {
        refresh::ensure_db();
        db::with_conn(|c| Ok(load_form_from(c))).unwrap_or_default()
    }
}

/// Switch the form to another provider and show that provider's own saved
/// key, model and base URL. Unsaved edits stay in the in-memory drafts.
pub fn switch_provider(form: &mut SettingsForm, id: &str) {
    if !ai::PRESETS.iter().any(|p| p.id == id) {
        return;
    }
    let current = ProviderConfig {
        base_url: form.base_url.clone(),
        model: form.model.clone(),
        api_key: form.api_key.clone(),
    };
    form.drafts.insert(form.preset.clone(), current);
    form.preset = id.to_string();
    let next = form
        .drafts
        .get(id)
        .cloned()
        .unwrap_or_else(|| ProviderConfig {
            base_url: preset_defaults(id).map(|(b, _)| b.to_string()).unwrap_or_default(),
            model: preset_defaults(id).map(|(_, m)| m.to_string()).unwrap_or_default(),
            api_key: String::new(),
        });
    form.base_url = next.base_url;
    form.model = next.model;
    form.api_key = next.api_key;
    form.test_status = None;
    form.save_status = None;
}

/// Write the form to the device database. Saves only the active provider's
/// credentials, then clears old scores so articles are scored again.
pub fn save(form: &SettingsForm) {
    let _ = db::with_conn(|c| {
        db::setting_set(c, "ai_preset", &form.preset)?;
        let cfg = ProviderConfig {
            base_url: form.base_url.trim().to_string(),
            model: form.model.trim().to_string(),
            api_key: form.api_key.trim().to_string(),
        };
        save_provider(c, &form.preset, &cfg)?;
        db::setting_set(c, "ai_translate_model", form.translate_model.trim())?;
        let thr = form
            .threshold
            .trim()
            .replace(',', ".")
            .parse::<f64>()
            .unwrap_or(7.0)
            .clamp(0.0, 10.0);
        db::setting_set(c, "interest_threshold", &format!("{:.1}", thr))?;
        if form.legacy_assign {
            let _ = db::meta_set(c, "legacy_key_unassigned", "0");
        }
        Ok(())
    });
    let list: Vec<scoring::Interest> = form
        .interests
        .iter()
        .filter_map(|r| {
            let topic = r.topic.trim().to_string();
            if topic.is_empty() {
                return None;
            }
            let w = r
                .weight
                .trim()
                .replace(',', ".")
                .parse::<f64>()
                .unwrap_or(1.0)
                .clamp(0.1, 5.0);
            Some(scoring::Interest { topic, weight: w })
        })
        .collect();
    scoring::save_interests(&list);
    let _ = db::with_conn(|c| db::reset_scores(c));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(conn: &Connection, key: &str, value: &str) {
        db::setting_set(conn, key, value).unwrap();
    }

    #[test]
    fn provider_keys_do_not_cross_contaminate() {
        let conn = db::memory_conn();
        save_provider(
            &conn,
            "groq",
            &ProviderConfig {
                base_url: "https://api.groq.com/openai/v1".to_string(),
                model: "llama".to_string(),
                api_key: "groq-secret".to_string(),
            },
        )
        .unwrap();
        save_provider(
            &conn,
            "gemini",
            &ProviderConfig {
                base_url: "https://generativelanguage.googleapis.com/v1beta/openai".to_string(),
                model: "gemini-flash".to_string(),
                api_key: "gemini-secret".to_string(),
            },
        )
        .unwrap();
        assert_eq!(load_provider(&conn, "groq").api_key, "groq-secret");
        assert_eq!(load_provider(&conn, "gemini").api_key, "gemini-secret");

        put(&conn, "ai_preset", "gemini");
        let cfg = resolve_ai_config(&conn, None).unwrap();
        assert_eq!(cfg.api_key, "gemini-secret");
        assert_eq!(cfg.model, "gemini-flash");

        // Saving Groq again must not overwrite Gemini.
        save_provider(
            &conn,
            "groq",
            &ProviderConfig {
                base_url: "https://api.groq.com/openai/v1".to_string(),
                model: "llama-new".to_string(),
                api_key: "groq-secret-2".to_string(),
            },
        )
        .unwrap();
        assert_eq!(load_provider(&conn, "gemini").api_key, "gemini-secret");
        assert_eq!(load_provider(&conn, "groq").api_key, "groq-secret-2");
    }

    #[test]
    fn switching_provider_shows_that_providers_key() {
        let conn = db::memory_conn();
        save_provider(
            &conn,
            "groq",
            &ProviderConfig {
                base_url: "https://api.groq.com/openai/v1".to_string(),
                model: "llama".to_string(),
                api_key: "groq-secret".to_string(),
            },
        )
        .unwrap();
        save_provider(
            &conn,
            "gemini",
            &ProviderConfig {
                base_url: "https://generativelanguage.googleapis.com/v1beta/openai".to_string(),
                model: "gemini-flash".to_string(),
                api_key: "gemini-secret".to_string(),
            },
        )
        .unwrap();
        put(&conn, "ai_preset", "groq");
        let mut form = load_form_from(&conn);
        assert_eq!(form.api_key, "groq-secret");
        switch_provider(&mut form, "gemini");
        assert_eq!(form.preset, "gemini");
        assert_eq!(form.api_key, "gemini-secret");
        assert_eq!(form.model, "gemini-flash");
        switch_provider(&mut form, "groq");
        assert_eq!(form.api_key, "groq-secret");
    }

    #[test]
    fn migration_assigns_legacy_key_to_saved_provider() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();
        put(&conn, "ai_preset", "groq");
        put(&conn, "ai_base_url", "https://api.groq.com/openai/v1");
        put(&conn, "ai_model", "llama");
        put(&conn, "ai_api_key", "legacy-secret");
        db::migrate_settings(&conn);
        assert_eq!(
            db::setting_get(&conn, "ai_provider.groq.api_key")
                .unwrap()
                .as_deref(),
            Some("legacy-secret")
        );
        // Legacy row is kept as a backup.
        assert_eq!(
            db::setting_get(&conn, "ai_api_key").unwrap().as_deref(),
            Some("legacy-secret")
        );
        // Gemini must not get the Groq key.
        assert_eq!(
            db::setting_get(&conn, "ai_provider.gemini.api_key").unwrap(),
            None
        );
    }

    #[test]
    fn migration_preserves_unassigned_legacy_key() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();
        put(&conn, "ai_api_key", "orphan-secret");
        db::migrate_settings(&conn);
        assert_eq!(
            db::setting_get(&conn, "ai_api_key").unwrap().as_deref(),
            Some("orphan-secret")
        );
        assert_eq!(
            db::setting_get(&conn, "ai_provider.groq.api_key").unwrap(),
            None
        );
        assert_eq!(
            db::meta_get(&conn, "legacy_key_unassigned")
                .unwrap()
                .as_deref(),
            Some("1")
        );
        assert_eq!(legacy_unassigned_key(&conn).as_deref(), Some("orphan-secret"));
    }

    #[test]
    fn key_mask_shows_only_last_four() {
        assert_eq!(key_mask("abcd1234").as_deref(), Some("••••1234"));
        assert_eq!(key_mask("   "), None);
    }
}
