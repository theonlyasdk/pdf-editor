use super::{DocumentDto, SharedState};
use pdf_core::commands::CommandManager;
use pdf_core::page_images::{
    create_image_document, ImagePlacement, ImageSource, PageFilter, PageFilterCommand,
};
use pdf_core::renderer::{encode_png_fast, encode_png_rgba, PdfRenderer};
use pdf_core::types::PageInfo;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn create_image_pdf(
    sources: Vec<ImageSource>,
    placement: ImagePlacement,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let expected = {
            let lock = state.lock();
            (lock.doc_uid, lock.cmd_mgr.revision_id())
        };
        let doc = create_image_document(sources, placement).map_err(|error| error.to_string())?;
        let mut lock = state.lock();
        if expected != (lock.doc_uid, lock.cmd_mgr.revision_id()) {
            return Err(
                "The document changed while the images were importing. Drop the images again."
                    .into(),
            );
        }
        lock.doc = Some(doc);
        lock.current_path = None;
        lock.custom_name = None;
        lock.file_size_bytes = 0;
        lock.cmd_mgr = CommandManager::new();
        lock.cmd_mgr.bump_revision_dirty();
        if lock.renderer.is_none() {
            lock.renderer = PdfRenderer::new().ok().map(Arc::new);
        }
        lock.ensure_worker_pool();
        lock.reset_page_tracking(None);
        lock.to_dto()
    })
    .await
    .map_err(|error| error.to_string())?
}

fn width_with_max_edge(page: &PageInfo, max_edge: f64) -> f64 {
    max_edge * (page.width / page.height).min(1.0)
}

#[tauri::command]
pub async fn preview_page_filter(
    page_index: usize,
    filter: Option<PageFilter>,
    state: State<'_, SharedState>,
) -> Result<tauri::ipc::Response, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let (source_id, bytes, renderer, doc_uid, page_uid, revision, target_width) = {
            let mut lock = state.lock();
            let page = lock
                .doc
                .as_ref()
                .ok_or("No document open")?
                .get_page_info(page_index)
                .map_err(|error| error.to_string())?;
            let (source_id, bytes, renderer) = lock.ensure_render_source()?;
            (
                source_id,
                bytes,
                renderer,
                lock.doc_uid,
                lock.page_uids[page_index],
                lock.page_revisions[page_index],
                width_with_max_edge(&page, 720.0).round().max(1.0) as u32,
            )
        };
        let bitmap = if let Some(bitmap) =
            renderer.get_cached_rgba(doc_uid, page_uid, revision, target_width)
        {
            bitmap
        } else {
            let bitmap = Arc::new(
                renderer
                    .render_page_rgba_for_source(source_id, bytes, page_index, target_width, None)
                    .map_err(|error| error.to_string())?,
            );
            renderer.put_cached_rgba(
                doc_uid,
                page_uid,
                revision,
                target_width,
                Arc::clone(&bitmap),
            );
            bitmap
        };
        let png = if let Some(filter) = filter {
            let original = bitmap.rgba();
            let colors = filter
                .colors(bitmap.width, bitmap.height, original)
                .map_err(|error| error.to_string())?;
            let mut rgba = original.to_vec();
            for (pixel, rgb) in rgba.chunks_exact_mut(4).zip(colors) {
                pixel[..3].copy_from_slice(&rgb);
            }
            encode_png_rgba(bitmap.width, bitmap.height, &rgba)
        } else {
            encode_png_fast(&bitmap)
        };
        png.map(tauri::ipc::Response::new)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn apply_page_filter(
    mut pages: Vec<usize>,
    filter: PageFilter,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    pages.sort_unstable();
    pages.dedup();
    if pages.is_empty() {
        return Err("Choose at least one page.".into());
    }
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let (mut filtered, source_id, bytes, renderer, doc_uid, revision) = {
            let mut lock = state.lock();
            let doc = lock.doc.as_ref().ok_or("No document open")?;
            doc.get_page_id(*pages.last().unwrap())
                .map_err(|error| error.to_string())?;
            let filtered = doc.clone();
            let (source_id, bytes, renderer) = lock.ensure_render_source()?;
            (
                filtered,
                source_id,
                bytes,
                renderer,
                lock.doc_uid,
                lock.cmd_mgr.revision_id(),
            )
        };
        for &index in &pages {
            let page = filtered
                .get_page_info(index)
                .map_err(|error| error.to_string())?;
            // Aim for 300 DPI and bound both bitmap dimensions on oversized PDF pages.
            let target_width = (page.width * 300.0 / 72.0)
                .min(width_with_max_edge(&page, 6000.0))
                .round()
                .max(1.0) as u32;
            let bitmap = renderer
                .render_page_rgba_for_source(
                    source_id,
                    Arc::clone(&bytes),
                    index,
                    target_width,
                    None,
                )
                .map_err(|error| error.to_string())?;
            filter
                .replace_page(
                    &mut filtered,
                    &page,
                    bitmap.width,
                    bitmap.height,
                    bitmap.rgba(),
                )
                .map_err(|error| error.to_string())?;
        }
        filtered.doc.prune_objects();

        let mut lock = state.lock();
        if (doc_uid, revision) != (lock.doc_uid, lock.cmd_mgr.revision_id()) {
            return Err(
                "The document changed while the filter was processing. Apply the filter again."
                    .into(),
            );
        }
        let command = PageFilterCommand::new(
            lock.doc.as_ref().ok_or("No document open")?,
            filtered,
            pages,
        );
        lock.execute_cmd(Box::new(command))
            .map_err(|error| error.to_string())?;
        lock.to_dto()
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn read_image_data_url(path: String) -> Result<String, String> {
    use base64::Engine as _;
    let p = std::path::Path::new(&path);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => return Err("Only PNG, JPEG and WebP images are supported.".to_string()),
    };
    let meta = std::fs::metadata(p).map_err(|e| format!("Could not read image: {e}"))?;
    if meta.len() > 25 * 1024 * 1024 {
        return Err("Image file exceeds 25 MB limit.".to_string());
    }
    let bytes = std::fs::read(p).map_err(|e| format!("Could not read image: {e}"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{b64}"))
}
