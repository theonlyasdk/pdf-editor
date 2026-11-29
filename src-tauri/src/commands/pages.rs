use super::{DocumentDto, SharedState};
use pdf_core::batch_overlay::BatchOverlayCommand;
use pdf_core::commands::{
    CropPagesCommand, DeletePagesCommand, InsertBlankPageCommand, MergePdfCommand,
    ReorderPagesCommand, RotatePagesCommand,
};
use pdf_core::range_parser::parse_page_range;
use pdf_core::types::{BatchOverlayOptions, PageBox};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub fn reorder_pages(
    new_order: Vec<usize>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let (previous_ids, new_ids) = {
        let doc = lock.doc.as_ref().ok_or("No doc")?;
        let prev: Vec<_> = (0..doc.page_count())
            .map(|i| doc.get_page_id(i).unwrap())
            .collect();
        let next: Vec<_> = new_order.iter().map(|&idx| prev[idx]).collect();
        (prev, next)
    };
    let cmd = Box::new(ReorderPagesCommand {
        previous_ids,
        new_ids,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn rotate_pages(
    pages: Vec<usize>,
    delta_deg: i32,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let cmd = Box::new(RotatePagesCommand { pages, delta_deg });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn crop_pages(
    pages: Vec<usize>,
    crop_box: Option<PageBox>,
    keep_page_size: Option<bool>,
    rotation_deg: Option<f64>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let doc = lock.doc.as_ref().ok_or("No document open")?;
    let mut previous_boxes = Vec::with_capacity(pages.len());
    let mut new_boxes = Vec::with_capacity(pages.len());
    for &index in &pages {
        let page = doc
            .get_page_info(index)
            .map_err(|error| error.to_string())?;
        previous_boxes.push(page.crop_box);
        let new_box = crop_box
            .map(|crop| {
                page.viewport_crop(crop)
                    .ok_or_else(|| format!("Crop is outside page {}", index + 1))
            })
            .transpose()?;
        new_boxes.push(new_box);
    }
    let rot = rotation_deg.unwrap_or(0.0);
    if (keep_page_size == Some(true) || rot.abs() >= 1e-4) && crop_box.is_some() {
        let targets = pages
            .into_iter()
            .zip(new_boxes.into_iter().flatten())
            .map(|(page, rect)| (page, rect, rot))
            .collect();
        lock.execute_cmd(Box::new(
            pdf_core::resize_crop::ResizeCropPages::with_rotation(targets),
        ))
        .map_err(|error| error.to_string())?;
        return lock.to_dto();
    }

    let cmd = Box::new(CropPagesCommand {
        pages,
        previous_boxes,
        new_boxes,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn delete_pages(
    pages: Vec<usize>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let (stored_pages, previous_page_ids) = {
        let doc = lock.doc.as_ref().ok_or("No doc")?;
        let mut list = Vec::new();
        let prev_ids: Vec<_> = (0..doc.page_count())
            .map(|i| doc.get_page_id(i).unwrap())
            .collect();
        for &p in &pages {
            let id = doc.get_page_id(p).map_err(|e| e.to_string())?;
            let dict = doc
                .doc
                .get_dictionary(id)
                .map_err(|e| e.to_string())?
                .clone();
            list.push((id, dict));
        }
        (list, prev_ids)
    };

    let cmd = Box::new(DeletePagesCommand {
        deleted_positions: pages,
        stored_pages,
        previous_page_ids,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn duplicate_pages(
    pages: Vec<usize>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let doc = lock.doc.as_mut().ok_or("No document open")?;
    doc.duplicate_pages(&pages).map_err(|e| e.to_string())?;
    lock.cmd_mgr.bump_revision_dirty();
    lock.sync_structural_page_tracking();
    lock.invalidate_render_source();
    lock.to_dto()
}

#[tauri::command]
pub fn insert_blank_page(
    at_index: usize,
    width: f64,
    height: f64,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let cmd = Box::new(InsertBlankPageCommand {
        at_index,
        width,
        height,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn evaluate_range(expression: String, total_pages: usize) -> Result<Vec<usize>, String> {
    parse_page_range(&expression, total_pages).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn merge_pdf(
    paths: Vec<String>,
    insert_at: Option<usize>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        if paths.is_empty() {
            return Err("No PDF files selected to merge".to_string());
        }
        let mut lock = state.lock();
        let cmd = Box::new(MergePdfCommand::new(paths, insert_at));
        lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
        lock.to_dto()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn extract_pages(
    pages: Vec<usize>,
    target_path: String,
    state: State<'_, SharedState>,
) -> Result<(), String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let doc = {
            let lock = state.lock();
            lock.doc.as_ref().ok_or("No document open")?.clone()
        };
        doc.extract_pages(&pages, &target_path)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn apply_watermark_or_page_numbers(
    options: BatchOverlayOptions,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let cmd = Box::new(BatchOverlayCommand::new(options));
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub async fn detect_crop_margins(
    page_index: usize,
    state: State<'_, SharedState>,
) -> Result<PageBox, String> {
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
        renderer
            .detect_crop_margins_arc(
                source_id,
                bytes,
                page_index,
                page_info.width,
                page_info.height,
                None,
            )
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
