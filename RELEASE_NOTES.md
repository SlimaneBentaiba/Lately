# Lately v0.12

## What's New

- **Reader redesign:** the article screen now matches the new editorial mockup.
  - Clean breadcrumb (`Section / Source`), large Playfair Display headline and
    one quiet metadata line with reading time (`X min read`).
  - Top action row with offline inline SVG icons: **Save**, **Not interested**,
    **Summarize** and **Open original**. The summary opens directly under the
    action row and still translates with `AR`.
  - Desktop reads in a centered container with a balanced 2-column article body
    and a drop cap. Mobile stays single column. Arabic RTL never shows a drop cap.
  - Muted warm-sand accent in Night and muted ink in Paper for metadata,
    actions and the drop cap. Paper background is now `#ece8df`; Night stays `#000`.
  - Full-color images and Related Stories sit below the article text, out of the
    header.
- **Top bar:** the back arrow on Reader is now visible on Android too, with a
  48px touch target.

## Fixes and tests

- Added a unit test for the new `min read` calculation (about 200 words per
  minute, minimum 1).
