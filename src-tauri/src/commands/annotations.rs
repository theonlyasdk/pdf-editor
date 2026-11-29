use super::{DocumentDto, SharedState};
use pdf_core::commands::{AddAnnotationCommand, DeleteAnnotationCommand, ModifyAnnotationCommand};
use pdf_core::redaction::{
    apply_area_redactions as core_apply_area_redactions, apply_cover_erase, apply_true_redact,
};
use pdf_core::types::{AnnotationDto, AnnotationType, AreaRedactItem, PageBox};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::State;

static IMAGE_ANNOT_COUNTER: AtomicU64 = AtomicU64::new(1);

#[tauri::command]
pub fn add_annotation(
    mut annotation: AnnotationDto,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let page_index = annotation.page_index;
    let page = lock
        .doc
        .as_ref()
        .ok_or("No document open")?
        .get_page_info(page_index)
        .map_err(|error| error.to_string())?;
    annotation.rect = page
        .viewport_crop(annotation.rect)
        .ok_or("Annotation is outside the page")?;
    if let Some(points) = &mut annotation.points {
        for point in points.iter_mut().flatten() {
            *point = page.viewport_point(point.x, point.y);
        }
    }
    let cmd = Box::new(AddAnnotationCommand {
        page_index,
        annotation,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn delete_annotation(
    page_index: usize,
    annotation_id: String,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let snapshot = {
        let doc = lock.doc.as_ref().ok_or("No doc")?;
        doc.annotations
            .get(&page_index)
            .and_then(|list| list.iter().find(|a| a.id == annotation_id).cloned())
            .ok_or("Annotation not found")?
    };
    let cmd = Box::new(DeleteAnnotationCommand {
        page_index,
        snapshot,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn cover_erase(
    page_index: usize,
    rect: PageBox,
    color: String,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let doc = lock.doc.as_mut().ok_or("No document open")?;
    let rect = doc
        .get_page_info(page_index)
        .map_err(|e| e.to_string())?
        .viewport_crop(rect)
        .ok_or("Cover is outside the page")?;
    apply_cover_erase(doc, page_index, rect, &color).map_err(|e| e.to_string())?;
    lock.cmd_mgr.bump_revision_dirty();
    lock.bump_page_revisions(&[page_index]);
    lock.invalidate_render_source();
    lock.to_dto()
}

#[tauri::command]
pub fn true_redact(
    page_index: usize,
    text: Option<String>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let doc = lock.doc.as_mut().ok_or("No document open")?;
    if text
        .as_deref()
        .is_none_or(|phrase| phrase.trim().is_empty())
    {
        return Err("Enter the text to remove from this page.".into());
    }
    apply_true_redact(
        doc,
        page_index,
        PageBox::new(0.0, 0.0, 0.0, 0.0),
        text.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    lock.cmd_mgr.bump_revision_dirty();
    lock.bump_page_revisions(&[page_index]);
    lock.invalidate_render_source();
    lock.to_dto()
}

#[tauri::command]
pub fn update_annotation(
    mut annotation: AnnotationDto,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let page_index = annotation.page_index;
    let (old_state, page) = {
        let doc = lock.doc.as_ref().ok_or("No document open")?;
        let old = doc
            .annotations
            .get(&page_index)
            .and_then(|list| list.iter().find(|a| a.id == annotation.id).cloned())
            .ok_or("Annotation not found")?;
        let page = doc
            .get_page_info(page_index)
            .map_err(|error| error.to_string())?;
        (old, page)
    };

    annotation.rect = page
        .viewport_crop(annotation.rect)
        .ok_or("Annotation is outside the page")?;
    if let Some(points) = &mut annotation.points {
        for point in points.iter_mut().flatten() {
            *point = page.viewport_point(point.x, point.y);
        }
    }
    if annotation.annot_type == AnnotationType::Image && annotation.image_base64.is_none() {
        annotation.image_base64 = old_state.image_base64.clone();
    }

    let cmd = Box::new(ModifyAnnotationCommand {
        page_index,
        old_state,
        new_state: annotation,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn apply_area_redactions(
    items: Vec<AreaRedactItem>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let doc = lock.doc.as_mut().ok_or("No document open")?;
    let mut pdf_items = Vec::with_capacity(items.len());
    for item in items {
        let page = doc
            .get_page_info(item.page_index)
            .map_err(|e| e.to_string())?;
        let pdf_rect = page
            .viewport_crop(item.rect)
            .ok_or_else(|| format!("Redaction area is outside page {}", item.page_index + 1))?;
        pdf_items.push(AreaRedactItem {
            page_index: item.page_index,
            rect: pdf_rect,
        });
    }
    let affected: Vec<usize> = pdf_items.iter().map(|item| item.page_index).collect();
    core_apply_area_redactions(doc, &pdf_items).map_err(|e| e.to_string())?;
    lock.cmd_mgr.bump_revision_dirty();
    lock.bump_page_revisions(&affected);
    lock.invalidate_render_source();
    lock.to_dto()
}

#[tauri::command]
pub fn add_image_annotation(
    page_index: usize,
    rect: PageBox,
    image_base64: String,
    opacity: f32,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    pdf_core::annotations::decode_image_base64(&image_base64).map_err(|e| e.to_string())?;

    let mut lock = state.lock();
    let page = lock
        .doc
        .as_ref()
        .ok_or("No document open")?
        .get_page_info(page_index)
        .map_err(|e| e.to_string())?;
    let pdf_rect = page
        .viewport_crop(rect)
        .ok_or("Image annotation is outside the page")?;

    let seq = IMAGE_ANNOT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let annotation = AnnotationDto {
        id: format!("img-{}-{}", lock.cmd_mgr.revision_id(), seq),
        page_index,
        annot_type: AnnotationType::Image,
        rect: pdf_rect,
        color: "#000000".to_string(),
        fill_color: None,
        stroke_width: 0.0,
        opacity: f64::from(opacity).clamp(0.0, 1.0),
        text: None,
        font_size: None,
        font_family: None,
        points: None,
        author: None,
        modified_date: None,
        locked: false,
        image_base64: Some(image_base64),
    };

    let cmd = Box::new(AddAnnotationCommand {
        page_index,
        annotation,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}
