from pathlib import Path

p = Path("src/main.rs")
text = p.read_text()

edits = [
    (
        "mod settings;\nmod translate;",
        "mod settings;\nmod settings_ui;\nmod shell;\nmod translate;",
    ),
    (
        "fn main() {\n    dioxus::launch(App);\n}",
        "fn main() {\n    let cfg = shell::platform_config(shell::index_html());\n    dioxus::LaunchBuilder::new().with_cfg(cfg).launch(App);\n}",
    ),
    (
        "    let mut theme = use_signal(move || initial_theme);\n",
        "    let mut theme = use_signal(move || initial_theme);\n    use_context_provider(|| theme);\n",
    ),
    (
        "        document::Stylesheet { href: MAIN_CSS }\n",
        "",
    ),
    (
        "Screen::Settings => rsx! { SettingsScreen {} },",
        "Screen::Settings => rsx! { settings_ui::SettingsScreen {} },",
    ),
]

for old, new in edits:
    count = text.count(old)
    if count != 1:
        raise SystemExit(f"ERROR: expected 1 match, found {count}: {old[:60]!r}")
    text = text.replace(old, new, 1)

p.write_text(text)
print("main.rs updated")
