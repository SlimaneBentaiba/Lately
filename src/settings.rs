use crate::ai;
use crate::db;
use crate::refresh;
use crate::scoring;

#[derive(Clone, PartialEq, Debug)]
pub struct InterestRow {
    pub topic: String,
    pub weight: String,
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
}

pub fn preset_defaults(id: &str) -> Option<(&'static str, &'static str)> {
    ai::PRESETS
        .iter()
        .find(|p| p.id == id)
        .map(|p| (p.base_url, p.model))
}

impl SettingsForm {
    pub fn load() -> Self {
        refresh::ensure_db();
        let (preset, base, model, key, tmodel, thr) = db::with_conn(|c| {
            Ok((
                db::setting_get(c, "ai_preset")?.unwrap_or_default(),
                db::setting_get(c, "ai_base_url")?.unwrap_or_default(),
                db::setting_get(c, "ai_model")?.unwrap_or_default(),
                db::setting_get(c, "ai_api_key")?.unwrap_or_default(),
                db::setting_get(c, "ai_translate_model")?.unwrap_or_default(),
                db::setting_get(c, "interest_threshold")?.unwrap_or_default(),
            ))
        })
        .unwrap_or_default();
        let preset = if preset.trim().is_empty() {
            "groq".to_string()
        } else {
            preset
        };
        let threshold = if thr.trim().is_empty() {
            "7".to_string()
        } else {
            thr
        };
        let interests = scoring::load_interests()
            .into_iter()
            .map(|i| InterestRow {
                topic: i.topic,
                weight: format!("{:.1}", i.weight),
            })
            .collect();
        SettingsForm {
            preset,
            base_url: base,
            model,
            api_key: key,
            translate_model: tmodel,
            threshold,
            interests,
            save_status: None,
            test_status: None,
            test_busy: false,
        }
    }
}

/// Write the form to the device database. Clears old scores so articles are scored again.
pub fn save(form: &SettingsForm) {
    let _ = db::with_conn(|c| {
        db::setting_set(c, "ai_preset", &form.preset)?;
        db::setting_set(c, "ai_base_url", form.base_url.trim())?;
        db::setting_set(c, "ai_model", form.model.trim())?;
        db::setting_set(c, "ai_api_key", form.api_key.trim())?;
        db::setting_set(c, "ai_translate_model", form.translate_model.trim())?;
        let thr = form
            .threshold
            .trim()
            .replace(',', ".")
            .parse::<f64>()
            .unwrap_or(7.0)
            .clamp(0.0, 10.0);
        db::setting_set(c, "interest_threshold", &format!("{:.1}", thr))?;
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
