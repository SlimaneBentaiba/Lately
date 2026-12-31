# Lately v0.13

## Fixes

- **Reader two-column layout:** the article body now fills both desktop
  columns, with the columns balanced by word count. The full-color hero image
  and its italic caption sit at the top of the right column. Mobile stays
  single column.
- **Article extractor:** paragraphs and headings (`<p>`, `<h2>`, `<h3>`,
  `<blockquote>`, `<li>`) now stay separate blocks, so words no longer glue
  together (`2026.So`, `(HAI).The`, `TechUS`). Articles saved by older
  versions are fetched again in the background to refresh their text.
- **Reading time:** `min read` now counts words across all paragraphs after
  the full text loads, not only the excerpt.

## Tests

- Added unit tests for adjacent `<p>` blocks, heading plus body blocks, inline
  markup and entities, glued legacy text, balanced column split, and reading
  time across all paragraphs.
