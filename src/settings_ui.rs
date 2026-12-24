use crate::ai;
use crate::settings::{self, InterestRow, SettingsForm};
use crate::Theme;
use dioxus::prelude::*;

fn key_url(preset: &str) -> Option<&'static str> {
    match preset {
        "groq" => Some("https://console.groq.com/keys"),
        "cerebras" => Some("https://cloud.cerebras.ai/"),
        "gemini" => Some("https://aistudio.google.com/apikey"),
        _ => None,
    }
}

fn saved_mask_for(id: &str) -> Option<String> {
    crate::refresh::ensure_db();
    crate::db::with_conn(|c| Ok(settings::saved_key_mask_for(c, id)))
        .ok()
        .flatten()
        .flatten()
}

fn legacy_key_value() -> Option<String> {
    crate::refresh::ensure_db();
    crate::db::with_conn(|c| crate::db::setting_get(c, "ai_api_key"))
        .ok()
        .flatten()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
}

fn test_ai(mut form: Signal<SettingsForm, SyncStorage>) {
    let g = form.read().clone();
    if g.test_busy {
        return;
    }
    let base = g.base_url.trim().to_string();
    let model = g.model.trim().to_string();
    let key = g.api_key.trim().to_string();
    if base.is_empty() || model.is_empty() || key.is_empty() {
        form.write().test_status =
            Some("Fill in the base URL, model and API key first.".to_string());
        return;
    }
    {
        let mut f = form.write();
        f.test_busy = true;
        f.test_status = Some("Testing the connection...".to_string());
        f.save_status = None;
    }
    std::thread::spawn(move || {
        let cfg = ai::AiConfig {
            base_url: base,
            model,
            api_key: key,
        };
        let res = ai::test_connection(&cfg);
        let msg = match res {
            Ok(()) => "Connection OK. The key works.".to_string(),
            Err(e) => format!("Connection failed. {}", e.user_message()),
        };
        let mut f = form.write();
        f.test_busy = false;
        f.test_status = Some(msg);
    });
}

fn paste_key(mut form: Signal<SettingsForm, SyncStorage>) {
    spawn(async move {
        let mut eval = document::eval(
            "navigator.clipboard.readText().then(function (t) { dioxus.send(t); }).catch(function () { dioxus.send(''); });",
        );
        if let Ok(text) = eval.recv::<String>().await {
            let text = text.trim().to_string();
            if !text.is_empty() {
                form.write().api_key = text;
            }
        }
    });
}

fn save_all(mut form: Signal<SettingsForm, SyncStorage>) {
    let g = form.read().clone();
    settings::save(&g);
    let mut f = form.write();
    f.test_status = None;
    f.save_status = Some(format!("Saved on this device for {}.", provider_label(&g.preset)));
    f.legacy_unassigned = false;
    f.legacy_assign = false;
}

fn provider_label(id: &str) -> String {
    ai::PRESETS
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.label.to_string())
        .unwrap_or_else(|| "provider".to_string())
}

fn choose_theme(mut theme: Signal<Theme>, next: Theme) {
    theme.set(next);
    crate::save_theme(next);
}

fn provider_row(p: &'static ai::Preset, form: Signal<SettingsForm, SyncStorage>) -> Element {
    let selected = form.read().preset == p.id;
    let id = p.id;
    let label = p.label;
    rsx! {
        button {
            class: if selected { "provider-row provider-on" } else { "provider-row" },
            r#type: "button",
            "aria-pressed": "{selected}",
            "aria-label": "Select {label} as AI provider",
            onclick: move |_| {
                let mut g = form.write();
                settings::switch_provider(&mut *g, id);
            },
            span { class: "provider-mark", if selected { "✓" } else { "" } }
            span { "{label}" }
        }
    }
}

#[component]
pub fn SettingsScreen() -> Element {
    crate::refresh::ensure_db();
    let mut form = use_signal_sync(SettingsForm::load);
    let mut show_key = use_signal(|| false);
    let theme_sig = use_context::<Signal<Theme>>();
    let sections: Vec<String> = crate::db::with_conn(|c| crate::db::sections(c))
        .unwrap_or_default()
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    let sections_line = if sections.is_empty() {
        "The default sections load after the first refresh.".to_string()
    } else {
        sections.join(" · ")
    };
    let f = form();
    let current_theme = theme_sig();
    let saved_mask = saved_mask_for(&f.preset);
    let status = f.test_status.clone().or_else(|| f.save_status.clone());
    let is_custom = f.preset == "custom";
    let testing = f.test_busy;
    let provider_label = provider_label(&f.preset);
    let link_url = key_url(&f.preset);
    let paper_on = current_theme == Theme::Paper;
    let night_on = current_theme == Theme::Night;
    let legacy_available = f.legacy_unassigned;

    rsx! {
        main { class: "settings",
            div { class: "section-head",
                div { class: "kicker", "Lately" }
                h2 { class: "section-title", "Settings" }
            }

            section { class: "settings-section",
                h3 { class: "settings-h", "AI" }
                p { class: "settings-note",
                    "Each provider keeps its own API key, model and base URL, saved only on this device (not encrypted). Keys are never logged."
                }

                h4 { class: "settings-step",
                    span { class: "step-num", "1" }
                    "Choose a provider"
                }
                div { class: "provider-list",
                    for p in ai::PRESETS.iter() {
                        {provider_row(p, form)}
                    }
                }

                h4 { class: "settings-step",
                    span { class: "step-num", "2" }
                    "API key"
                }
                label { class: "field",
                    span { class: "field-label", "API key" }
                    div { class: "key-row",
                        input {
                            r#type: if show_key() { "text" } else { "password" },
                            class: "field-input",
                            autocomplete: "off",
                            spellcheck: "false",
                            aria_label: "API key for {provider_label}",
                            value: "{f.api_key}",
                            oninput: move |e| form.write().api_key = e.value()
                        }
                        button {
                            class: "btn btn-small",
                            r#type: "button",
                            "aria-label": if show_key() { "Hide API key" } else { "Show API key" },
                            onclick: move |_| {
                                let v = show_key();
                                show_key.set(!v);
                            },
                            if show_key() { "Hide" } else { "Show" }
                        }
                        button {
                            class: "btn btn-small",
                            r#type: "button",
                            "aria-label": "Paste API key from clipboard",
                            onclick: move |_| paste_key(form),
                            "Paste"
                        }
                    }
                }
                if let Some(mask) = saved_mask.clone() {
                    p { class: "settings-note saved-key",
                        "A key is saved for {provider_label} on this device: {mask}"
                    }
                }
                if saved_mask.is_none() {
                    p { class: "settings-note saved-key",
                        "No key is saved for {provider_label} yet."
                    }
                }
                if legacy_available {
                    p { class: "settings-note saved-key",
                        "An API key from an older version is saved but not assigned to a provider. It is kept safe. Tap below to load it for {provider_label}, then Save."
                    }
                    div { class: "settings-actions",
                        button {
                            class: "btn btn-small",
                            r#type: "button",
                            onclick: move |_| {
                                if let Some(key) = legacy_key_value() {
                                    let mut g = form.write();
                                    g.api_key = key;
                                    g.legacy_assign = true;
                                    g.legacy_unassigned = false;
                                    g.save_status = Some("Old key loaded. Tap Save to use it for this provider.".to_string());
                                }
                            },
                            "Use old saved key"
                        }
                    }
                }
                if let Some(url) = link_url {
                    button {
                        class: "link-btn",
                        r#type: "button",
                        onclick: move |_| crate::reader::open_url(url),
                        "Get a key for {provider_label}"
                    }
                }

                h4 { class: "settings-step",
                    span { class: "step-num", "3" }
                    "Model"
                }
                label { class: "field",
                    span { class: "field-label", "Model" }
                    input {
                        r#type: "text",
                        class: "field-input",
                        autocomplete: "off",
                        spellcheck: "false",
                        aria_label: "Model for {provider_label}",
                        value: "{f.model}",
                        oninput: move |e| form.write().model = e.value()
                    }
                }
                if is_custom {
                    label { class: "field",
                        span { class: "field-label", "Base URL" }
                        input {
                            r#type: "url",
                            class: "field-input",
                            autocomplete: "off",
                            spellcheck: "false",
                            aria_label: "Custom OpenAI-compatible base URL",
                            placeholder: "https://example.com/v1",
                            value: "{f.base_url}",
                            oninput: move |e| form.write().base_url = e.value()
                        }
                    }
                }
                label { class: "field",
                    span { class: "field-label", "Translation model (optional)" }
                    input {
                        r#type: "text",
                        class: "field-input",
                        autocomplete: "off",
                        spellcheck: "false",
                        aria_label: "Translation model",
                        placeholder: "Same as the model above",
                        value: "{f.translate_model}",
                        oninput: move |e| form.write().translate_model = e.value()
                    }
                }

                div { class: "settings-actions",
                    button {
                        class: "btn",
                        r#type: "button",
                        disabled: testing,
                        onclick: move |_| test_ai(form),
                        if testing { "Testing..." } else { "Test connection" }
                    }
                    button {
                        class: "btn btn-primary",
                        r#type: "button",
                        onclick: move |_| save_all(form),
                        "Save"
                    }
                    if let Some(s) = status.clone() {
                        span { class: "status-text", "role": "status", "{s}" }
                    }
                }
            }

            section { class: "settings-section",
                h3 { class: "settings-h", "Interests" }
                p { class: "settings-note",
                    "Topics and keywords used to score stories. Higher weight means more important."
                }
                for (idx, row) in f.interests.iter().enumerate() {
                    div { class: "interest-row", key: "{idx}",
                        label { class: "field",
                            span { class: "field-label", "Topic or keyword" }
                            input {
                                r#type: "text",
                                class: "field-input",
                                autocomplete: "off",
                                spellcheck: "false",
                                value: "{row.topic}",
                                oninput: move |e| {
                                    let mut g = form.write();
                                    if let Some(r) = g.interests.get_mut(idx) {
                                        r.topic = e.value();
                                    }
                                }
                            }
                        }
                        label { class: "field",
                            span { class: "field-label", "Weight" }
                            input {
                                r#type: "number",
                                inputmode: "decimal",
                                min: "0.1",
                                max: "5",
                                step: "0.1",
                                class: "field-input",
                                value: "{row.weight}",
                                oninput: move |e| {
                                    let mut g = form.write();
                                    if let Some(r) = g.interests.get_mut(idx) {
                                        r.weight = e.value();
                                    }
                                }
                            }
                        }
                        button {
                            class: "btn btn-small row-remove",
                            r#type: "button",
                            aria_label: "Remove interest",
                            onclick: move |_| {
                                let mut g = form.write();
                                if idx < g.interests.len() {
                                    g.interests.remove(idx);
                                }
                            },
                            "×"
                        }
                    }
                }
                div { class: "settings-actions",
                    button {
                        class: "btn",
                        r#type: "button",
                        onclick: move |_| {
                            form.write().interests.push(InterestRow {
                                topic: String::new(),
                                weight: "1.0".to_string(),
                            });
                        },
                        "Add interest"
                    }
                }
                label { class: "field",
                    span { class: "field-label", "Worth your interest at score (0 to 10)" }
                    input {
                        r#type: "number",
                        inputmode: "decimal",
                        min: "0",
                        max: "10",
                        step: "0.5",
                        class: "field-input",
                        value: "{f.threshold}",
                        oninput: move |e| form.write().threshold = e.value()
                    }
                }
                p { class: "settings-note", "Press Save in the AI provider section to keep these changes." }
            }

            section { class: "settings-section",
                h3 { class: "settings-h", "Sources" }
                p { class: "settings-note", "Stories are fetched from the feeds stored on this device into these sections:" }
                p { class: "source-list", "{sections_line}" }
            }

            section { class: "settings-section",
                h3 { class: "settings-h", "Notifications" }
                p { class: "settings-note",
                    if crate::platform::notifications_available() {
                        "Notifications are available in this version of Lately."
                    } else {
                        "Notifications are not available in this version of Lately."
                    }
                }
            }

            section { class: "settings-section",
                h3 { class: "settings-h", "Appearance" }
                p { class: "settings-note", "Choose the Paper or Night theme. Your choice is saved on this device." }
                div { class: "theme-choices",
                    button {
                        class: if paper_on { "btn btn-primary" } else { "btn" },
                        r#type: "button",
                        onclick: move |_| choose_theme(theme_sig, Theme::Paper),
                        "Paper"
                    }
                    button {
                        class: if night_on { "btn btn-primary" } else { "btn" },
                        r#type: "button",
                        onclick: move |_| choose_theme(theme_sig, Theme::Night),
                        "Night"
                    }
                }
            }
        }
    }
}
