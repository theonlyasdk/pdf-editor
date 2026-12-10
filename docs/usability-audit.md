# Windows usability audit

The v0.6.1 release incorporates the Windows usability audit in `0880d0f` (save safety, navigation and DPI refresh) and `d819782` (Add text and pending redaction). Commit `018338d` aligns the JavaScript, Tauri and Rust versions for packaging.

## Changes

- **Add text** has on-screen placement instructions and supports pointer or keyboard placement. The editor focuses the text field and keeps the draft on errors. A placed annotation can be selected, edited, dragged or deleted.
- **Redact** distinguishes pending marks from permanent changes. Pending marks can be removed from the contextual controls or the page menu. Applying marks asks for confirmation and saving persists the removed content.
- Page and thumbnail rasters refresh when Windows scaling changes, including when WebView2 updates device pixel ratio without a resize event. Navigation updates the affected thumbnails as the active page changes.
- Saves replace files atomically, coordinate with document transitions, and preserve existing export files. Image export rasterizes in bounded batches.

## Verification

The frontend build and 63 frontend tests passed. Rust redaction tests checked area redaction and byte scrubbing. Native Windows checks used synthetic documents at 1280?800 with 125% scaling and 800?550 with 150% scaling. They covered inserting, editing, moving and deleting text, retaining a failed draft, removing pending marks, and reopening a PDF after permanent redaction. The 1,000-page thumbnail benchmark fell from 211 ms to 91 ms per 100 page changes.

The v0.6.1 portable build opened a synthetic PDF from its launch argument, rendered it, added text, rotated a page, and saved and reopened the result. The x64 NSIS and MSI archives passed integrity checks. The MSI product metadata matched 0.6.1.

## Known limits

Physical cross-monitor DPI changes, ClearType output, the native Save As picker, and physical printing were outside these checks. The opt-in **Cache all pages** mode can still retain unbounded raster memory for large or high-DPI documents.
