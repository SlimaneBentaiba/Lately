# Lately: personal news app (Android first)

Build a personal news reader named **Lately** (use exactly this name for the app label and UI title) with Dioxus, latest stable 0.7.x, not alpha. All app code, UI and logic, is Rust; CSS only for styling; no handwritten JavaScript. Target Android first; keep the code portable to desktop. No server, no accounts.

## Work order
Work in phases. After each phase, build, tell me how to test it, and wait for my OK. I am on Windows. Build the APK with GitHub Actions; I will not install Android Studio. Preview the UI on desktop first.
dioxus-cli may still be installing on my machine: don't install it yourself, and wait until I confirm before running dx.
1. Project setup, GitHub Actions workflow and a debug APK showing an empty black screen.
2. Fetching, storage and the Home screen.
3. Sidebar, section screens and the article reader.
4. AI layer: provider settings, translate button, summaries, relevance scoring.
5. Saved articles and Settings.
6. Background check and count-only notification.

## Design: vintage newspaper
Make the app look like a printed 1950s newspaper front page.
- Masthead: "Lately" in a blackletter font (UnifrakturMaguntia), centered and large, with a thin double rule under it. Under the rule, a one-line bar with the date on the left and "Since your last visit: N new" on the right, between thin rules.
- Fonts (OFL, from Google Fonts): UnifrakturMaguntia for the masthead, Playfair Display bold for headlines, Old Standard TT for body text and small labels. Download the font files and bundle them in the app (assets). Never load fonts from a CDN; the app must work offline.
- Themes, switchable in Settings:
  - Paper (default): warm off-white background (#ece8df), near-black ink (#1a1a1a), gray for secondary text.
  - Night: pure black #000 background, cream text (#e8e4da). Keep it OLED friendly.
  - No colors other than these, in both themes.
- Layout: thin 1px rules between stories and double rules between sections, no cards, no shadows, no rounded corners. Headlines in bold serif with an italic deck (the excerpt) under them. Section labels in small caps with wide letter spacing. Reader screen: large headline, byline and date line, drop cap on the first paragraph, justified text with hyphenation.
- Home: one lead story (large headline, large image), then the other stories in a compact list with small images beside the text, like a front page.
- Sidebar: styled as the "INSIDE" index box of a newspaper: section names with dotted leaders and the number of new articles on the right (Algeria ........ 12).
- Images: always full color, never black and white. Take the image URL from the feed (media:content, enclosure or og:image). In Rust, download it, resize it to at most 800px wide without upscaling, keep the original colors, and cache it on disk. Do not convert images to grayscale or apply CSS grayscale filters, so Home, Section, Reader and Related images all show in color. Show a caption line in small italic with the source name. If an article has no image, show none and keep the layout tidy.
- Entire interface in English. Respect Android safe areas and the back button; touch targets at least 48px.

## Screens
- Home: the 10 most important new stories, mixed across all sections. Each: headline, excerpt, source, time, section, and a color image when available.
- Sidebar: Home, each section with its count of unread articles, Saved, Settings.
- Section screen: all new articles of that section, newest first.
- Reader: the full article inside the app (title, source, date, clean text), with Save and "Open original".
- Settings: add, edit and remove sections, keywords and RSS sources; notification time; translation language and API key.

## Data
- Default sections: Algeria (politics), World, Technology (AI).
- Sources: RSS feeds, plus the GDELT DOC API for keyword topics (at most 1 request every 5 seconds). Test every default feed URL before adding it; never invent one.
- Store last_opened. "New" means published after the previous visit. Update it only after a successful fetch. Keep unread articles until read or 7 days old.
- Remove duplicates of the same story.
- Top 10 ranking: relevance score, then number of sources covering the story, then recency, with every section represented. Must also work without AI.
- Store data locally (SQLite).
- Full text: fetch the page in Rust and extract the main content with a readability library. Sanitize the HTML (no scripts, no remote trackers). If extraction fails or the site requires payment, show the excerpt and "Open original". Do not bypass paywalls.

## AI layer
- One generic client for any OpenAI-compatible chat completions API. Settings: provider preset (Groq, Cerebras, Gemini via its OpenAI-compatible endpoint, Custom), base URL, model name, API key. Never hardcode a key; store it on the device only and never log it. Test button in Settings.
- Keep requests small: send headlines and short excerpts, never full pages, unless I tap Summarize or Translate. Cache every result in SQLite. Handle rate limits (429) with backoff, a clear error message, and a fallback to non-AI behavior.
- Translate button (the reading experience must stay untouched):
  - One small, discreet floating button at the bottom right, on Home, section and Reader screens. No overlays, popups or panels.
  - Tap: translate only the text currently visible on screen (the headlines, excerpts or paragraphs inside the viewport) to natural Modern Standard Arabic, and replace them in place, right-to-left. Use one request for all visible blocks. Names, numbers and quotes must stay accurate.
  - Turn it off by tapping the button again, or by scrolling: as soon as the user scrolls away by a small threshold, the original English comes back. No flicker and no layout jump.
  - Cache translations per block; a cached block shows instantly. Show only a subtle loading state on the button itself, and a short error on failure or quota.
  - Detecting what is visible: use an IntersectionObserver. If Dioxus has no Rust API for it, a few lines of JS interop for this one purpose are allowed; tell me when you do it.
  - Translation model is configurable separately from the fast model in Settings (optional, defaults to the same one).
- Summarize: "Brief" button on Home and each section that gives a short summary of the new stories since my last visit; "Summarize" in the Reader.
- Relevance: Settings has an Interests list (topics and keywords, each with a weight). Score new articles in ONE request per refresh: send the interests and up to 50 headlines, get back a 0-10 score per article as JSON. Validate the JSON. Combine it with source count and recency. If the AI is unavailable, score by keyword matching only. Saving an article raises the weight of its topics; a "Not interested" action lowers them.
- Home ranking uses the relevance score; "worth your interest" means score >= 7 (configurable).

## Saved and notification
- Saved articles keep their text and work offline.
- Notification: never show headlines or article content. Only the count of new articles worth my interest (score >= 7), with a short friendly message that varies, for example "There's {n} news worth your interest.", "{n} stories are waiting for you.", "Your edition is ready: {n} stories you'll care about." Rotate the templates. Send nothing if the count is 0. Tapping it opens Lately.
- Background check: a periodic background job (2 or 3 times a day, times configurable in Settings) fetches feeds, scores them, and posts the notification. Android decides the exact timing, so do not promise precision. This needs native Android code (WorkManager and notification permission). Before writing any non-Rust code, tell me exactly what it is and ask me. Handle the Android 13+ notification permission and explain battery optimization settings in the app.

## Not in version 1
Accounts, cloud sync, iOS.

## Errors
Handle offline mode, failed feeds and empty sections without crashing.
