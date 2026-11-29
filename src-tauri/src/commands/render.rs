use super::SharedState;
use crate::worker_pool::RenderWorkerPool;
use parking_lot::Mutex;
use pdf_core::renderer::{encode_png_fast, encode_rgba_frame, PdfRenderer, RawBitmap};
use pdf_core::types::{LinkDto, SearchResult, TextSpanDto};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use tauri::State;

static RENDER_GENERATIONS: OnceLock<Mutex<HashMap<u64, Arc<AtomicU64>>>> = OnceLock::new();

fn generation_slot(queue_id: u64) -> Arc<AtomicU64> {
    let map = RENDER_GENERATIONS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut lock = map.lock();
    lock.entry(queue_id)
        .or_insert_with(|| Arc::new(AtomicU64::new(0)))
        .clone()
}

#[inline]
fn is_stale_generation(generation: Option<u64>, slot: Option<&Arc<AtomicU64>>) -> bool {
    match (generation, slot) {
        (Some(gen_id), Some(s)) => gen_id < s.load(Ordering::Acquire),
        _ => false,
    }
}

#[tauri::command]
pub async fn render_page(
    page_index: usize,
    target_width: u32,
    format: Option<String>,
    generation: Option<u64>,
    queue_id: Option<u64>,
    state: State<'_, SharedState>,
) -> Result<tauri::ipc::Response, String> {
    let gen_slot = generation.map(|_| generation_slot(queue_id.unwrap_or(0)));
    if let (Some(gen_id), Some(slot)) = (generation, gen_slot.as_ref()) {
        let prev = slot.fetch_max(gen_id, Ordering::AcqRel);
        if gen_id < prev {
            return Err("cancelled".to_string());
        }
    }

    let state = Arc::clone(state.inner());
    let want_png = matches!(format.as_deref(), Some("png"));
    tauri::async_runtime::spawn_blocking(move || {
        if is_stale_generation(generation, gen_slot.as_ref()) {
            return Err("cancelled".to_string());
        }

        enum RenderPlan {
            Hit(Arc<RawBitmap>),
            Miss {
                doc_uid: u64,
                page_uid: u64,
                page_rev: u64,
                source_id: u64,
                bytes: Arc<Vec<u8>>,
                renderer: Arc<PdfRenderer>,
                worker_pool: Option<Arc<RenderWorkerPool>>,
            },
        }

        let plan = {
            let mut lock = state.lock();
            if is_stale_generation(generation, gen_slot.as_ref()) {
                return Err("cancelled".to_string());
            }
            if generation.is_some() {
                if let Some(pool) = lock.worker_pool.as_ref() {
                    pool.wake_waiters();
                }
            }
            let page_uid = *lock
                .page_uids
                .get(page_index)
                .ok_or_else(|| format!("Page index {} out of range", page_index))?;
            let page_rev = *lock
                .page_revisions
                .get(page_index)
                .ok_or_else(|| format!("Page index {} out of range", page_index))?;
            let doc_uid = lock.doc_uid;
            let renderer = lock
                .renderer
                .as_ref()
                .ok_or("Renderer not initialized")?
                .clone();

            if let Some(cached) =
                renderer.get_cached_rgba(doc_uid, page_uid, page_rev, target_width)
            {
                RenderPlan::Hit(cached)
            } else {
                if is_stale_generation(generation, gen_slot.as_ref()) {
                    return Err("cancelled".to_string());
                }
                let (source_id, bytes, _) = lock.ensure_render_source()?;
                let worker_pool = lock.ensure_worker_pool();
                RenderPlan::Miss {
                    doc_uid,
                    page_uid,
                    page_rev,
                    source_id,
                    bytes,
                    renderer,
                    worker_pool,
                }
            }
        };

        let bitmap = match plan {
            RenderPlan::Hit(cached) => cached,
            RenderPlan::Miss {
                doc_uid,
                page_uid,
                page_rev,
                source_id,
                bytes,
                renderer,
                worker_pool,
            } => {
                if is_stale_generation(generation, gen_slot.as_ref()) {
                    return Err("cancelled".to_string());
                }
                let raw = if let Some(pool) = worker_pool {
                    match pool.render_page_rgba_cancellable(
                        source_id,
                        &bytes,
                        page_index,
                        target_width,
                        || is_stale_generation(generation, gen_slot.as_ref()),
                    ) {
                        Ok(bmp) => bmp,
                        Err(err) if err == "cancelled" => return Err(err),
                        Err(_) => {
                            if is_stale_generation(generation, gen_slot.as_ref()) {
                                return Err("cancelled".to_string());
                            }
                            renderer
                                .render_page_rgba_for_source(
                                    source_id,
                                    bytes,
                                    page_index,
                                    target_width,
                                    None,
                                )
                                .map_err(|e| e.to_string())?
                        }
                    }
                } else {
                    renderer
                        .render_page_rgba_for_source(
                            source_id,
                            bytes,
                            page_index,
                            target_width,
                            None,
                        )
                        .map_err(|e| e.to_string())?
                };
                if is_stale_generation(generation, gen_slot.as_ref()) {
                    return Err("cancelled".to_string());
                }
                let arc = Arc::new(raw);
                renderer.put_cached_rgba(
                    doc_uid,
                    page_uid,
                    page_rev,
                    target_width,
                    Arc::clone(&arc),
                );
                arc
            }
        };

        if is_stale_generation(generation, gen_slot.as_ref()) {
            return Err("cancelled".to_string());
        }

        if want_png {
            let png = encode_png_fast(&bitmap).map_err(|e| e.to_string())?;
            Ok(tauri::ipc::Response::new(png))
        } else {
            let frame = match Arc::try_unwrap(bitmap) {
                Ok(owned) => owned.frame,
                Err(shared) => encode_rgba_frame(&shared),
            };
            Ok(tauri::ipc::Response::new(frame))
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn search_document(
    query: String,
    case_sensitive: bool,
    is_regex: Option<bool>,
    state: State<'_, SharedState>,
) -> Result<Vec<SearchResult>, String> {
    let state = Arc::clone(state.inner());
    let use_regex = is_regex.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        let (source_id, renderer, bytes, pages) = {
            let mut lock = state.lock();
            let pages = {
                let doc = lock.doc.as_ref().ok_or("No document open")?;
                (0..doc.page_count())
                    .map(|index| doc.get_page_info(index))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?
            };
            let (source_id, bytes, renderer) = lock.ensure_render_source()?;
            (source_id, renderer, bytes, pages)
        };
        let mut results = if use_regex {
            renderer
                .search_document_regex_arc(source_id, bytes, &query, case_sensitive, None)
                .map_err(|e| e.to_string())?
        } else {
            renderer
                .search_document_arc(source_id, bytes, &query, case_sensitive, None)
                .map_err(|e| e.to_string())?
        };
        for hit in &mut results {
            for rect in &mut hit.bounding_boxes {
                *rect = pages[hit.page_index].pdf_rect_to_viewport(*rect);
            }
        }
        Ok(results)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn export_pages_as_images(
    pages: Vec<usize>,
    output_dir: String,
    format: String,
    dpi: u32,
    state: State<'_, SharedState>,
) -> Result<Vec<String>, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let (source_id, renderer, bytes, stem) = {
            let mut lock = state.lock();
            let (source_id, bytes, renderer) = lock.ensure_render_source()?;
            let stem = lock
                .current_path
                .as_ref()
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str())
                .unwrap_or("document")
                .to_string();
            (source_id, renderer, bytes, stem)
        };
        renderer
            .export_pages_as_images_arc(
                source_id,
                bytes,
                &pages,
                std::path::Path::new(&output_dir),
                &stem,
                &format,
                dpi,
                None,
            )
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_page_text_spans(
    page_index: usize,
    state: State<'_, SharedState>,
) -> Result<Vec<TextSpanDto>, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let (source_id, renderer, bytes, page_info) = {
            let mut lock = state.lock();
            let page_info = lock
                .doc
                .as_ref()
                .ok_or("No document open")?
                .get_page_info(page_index)
                .map_err(|e| e.to_string())?;
            let (source_id, bytes, renderer) = lock.ensure_render_source()?;
            (source_id, renderer, bytes, page_info)
        };
        let mut spans = renderer
            .extract_page_text_spans_arc(source_id, bytes, page_index, None)
            .map_err(|e| e.to_string())?;
        for span in &mut spans {
            span.rect = page_info.pdf_rect_to_viewport(span.rect);
        }
        Ok(spans)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_page_links(
    page_index: usize,
    state: State<'_, SharedState>,
) -> Result<Vec<LinkDto>, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let (source_id, renderer, bytes, page_info) = {
            let mut lock = state.lock();
            let page_info = lock
                .doc
                .as_ref()
                .ok_or("No document open")?
                .get_page_info(page_index)
                .map_err(|e| e.to_string())?;
            let (source_id, bytes, renderer) = lock.ensure_render_source()?;
            (source_id, renderer, bytes, page_info)
        };
        let mut links = renderer
            .extract_page_links_arc(source_id, bytes, page_index, None)
            .map_err(|e| e.to_string())?;
        for link in &mut links {
            link.rect = page_info.pdf_rect_to_viewport(link.rect);
        }
        Ok(links)
    })
    .await
    .map_err(|e| e.to_string())?
}
