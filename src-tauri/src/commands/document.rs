use super::session::clear_recovery_files;
use super::{DocumentDto, SharedState};
use pdf_core::commands::{
    CommandManager, StripMetadataCommand, UpdateMetadataCommand, UpdateOutlineCommand,
};
use pdf_core::document::DocumentState;
use pdf_core::persistence::safe_save;
use pdf_core::renderer::PdfRenderer;
use pdf_core::types::{DocumentMetadata, DocumentMetadataUpdate, OutlineItem};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn open_document(
    path: String,
    _password: Option<String>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let state = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let p = PathBuf::from(&path);
        if !p.exists() {
            return Err(format!("File does not exist: {}", path));
        }

        let bytes = std::fs::read(&p).map_err(|e| e.to_string())?;
        let doc = DocumentState::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let metadata = doc.get_metadata(bytes.len() as u64);

        let labels = doc.get_page_labels();
        let mut pages = Vec::new();
        for i in 0..doc.page_count() {
            let mut info = doc.get_page_info(i).map_err(|e| e.to_string())?;
            info.label = labels.get(i).cloned().flatten();
            pages.push(info);
        }

        let file_name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document.pdf")
            .to_string();

        let file_size = bytes.len() as u64;
        let mut lock = state.lock();
        lock.doc = Some(doc);
        lock.current_path = Some(p);
        lock.custom_name = None;
        lock.file_size_bytes = file_size;
        lock.cmd_mgr = CommandManager::new();

        if lock.renderer.is_none() {
            lock.renderer = PdfRenderer::new().ok().map(Arc::new);
        }
        lock.ensure_worker_pool();
        lock.reset_page_tracking(Some(bytes));

        Ok(DocumentDto {
            file_path: Some(path),
            file_name,
            page_count: pages.len(),
            pages,
            annotations: Vec::new(),
            metadata,
            can_undo: false,
            can_redo: false,
            is_dirty: false,
            revision_id: lock.cmd_mgr.revision_id(),
            page_revisions: lock.page_render_tokens(),
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub fn new_document(state: State<'_, SharedState>) -> Result<DocumentDto, String> {
    let doc = DocumentState::new_blank(612.0, 792.0).map_err(|e| e.to_string())?;
    let pages = vec![doc.get_page_info(0).map_err(|e| e.to_string())?];

    let mut lock = state.lock();
    lock.doc = Some(doc);
    lock.current_path = None;
    lock.custom_name = None;
    lock.file_size_bytes = 0;
    lock.cmd_mgr = CommandManager::new();

    if lock.renderer.is_none() {
        lock.renderer = PdfRenderer::new().ok().map(Arc::new);
    }
    lock.ensure_worker_pool();
    lock.reset_page_tracking(None);

    Ok(DocumentDto {
        file_path: None,
        file_name: "Untitled.pdf".to_string(),
        page_count: 1,
        pages,
        annotations: Vec::new(),
        metadata: DocumentMetadata {
            page_count: 1,
            ..Default::default()
        },
        can_undo: false,
        can_redo: false,
        is_dirty: false,
        revision_id: lock.cmd_mgr.revision_id(),
        page_revisions: lock.page_revisions.clone(),
    })
}

#[tauri::command]
pub fn undo(state: State<'_, SharedState>) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    lock.undo_cmd().map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn redo(state: State<'_, SharedState>) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    lock.redo_cmd().map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn save_document(
    make_backup: bool,
    app: tauri::AppHandle,
    state: State<'_, SharedState>,
) -> Result<(), String> {
    let mut lock = state.lock();
    let path = lock
        .current_path
        .clone()
        .ok_or("No save path specified, please use Save As")?;

    let doc = lock.doc.as_mut().ok_or("No document open")?;
    let mut snapshot = doc.clone();
    pdf_core::annotations::commit_annotations_to_pdf(&mut snapshot).map_err(|e| e.to_string())?;
    safe_save(&mut snapshot, &path, make_backup).map_err(|e| e.to_string())?;
    if let Ok(meta) = std::fs::metadata(&path) {
        lock.file_size_bytes = meta.len();
    }
    lock.cmd_mgr.mark_saved();
    clear_recovery_files(&app);
    Ok(())
}

#[tauri::command]
pub fn save_document_as(
    target_path: String,
    make_backup: bool,
    app: tauri::AppHandle,
    state: State<'_, SharedState>,
) -> Result<(), String> {
    let p = PathBuf::from(&target_path);
    let mut lock = state.lock();
    let doc = lock.doc.as_mut().ok_or("No document open")?;
    let mut snapshot = doc.clone();
    pdf_core::annotations::commit_annotations_to_pdf(&mut snapshot).map_err(|e| e.to_string())?;
    safe_save(&mut snapshot, &p, make_backup).map_err(|e| e.to_string())?;
    if let Ok(meta) = std::fs::metadata(&p) {
        lock.file_size_bytes = meta.len();
    }
    lock.current_path = Some(p);
    lock.custom_name = None;
    lock.cmd_mgr.mark_saved();
    clear_recovery_files(&app);
    Ok(())
}

#[tauri::command]
pub fn get_document_state(state: State<'_, SharedState>) -> Result<DocumentDto, String> {
    let lock = state.lock();
    lock.to_dto()
}

#[tauri::command]
pub fn update_metadata(
    metadata: DocumentMetadataUpdate,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let cmd = Box::new(UpdateMetadataCommand::new(metadata));
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn strip_metadata(state: State<'_, SharedState>) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let cmd = Box::new(StripMetadataCommand::new());
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn get_document_outline(state: State<'_, SharedState>) -> Result<Vec<OutlineItem>, String> {
    let lock = state.lock();
    let doc = lock.doc.as_ref().ok_or("No document open")?;
    doc.get_outline().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_document_outline(
    items: Vec<OutlineItem>,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let previous_outline = lock
        .doc
        .as_ref()
        .ok_or("No document open")?
        .get_outline()
        .map_err(|e| e.to_string())?;
    let cmd = Box::new(UpdateOutlineCommand {
        previous_outline,
        new_outline: items,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn rename_document(
    new_name: String,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Document name cannot be empty".to_string());
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.chars().any(|c| {
            matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
        })
    {
        return Err("Document name contains invalid filename characters".to_string());
    }

    let final_name = if trimmed.to_ascii_lowercase().ends_with(".pdf") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.pdf")
    };

    let mut lock = state.lock();
    if lock.doc.is_none() {
        return Err("No document open".to_string());
    }

    if let Some(old_path) = lock.current_path.clone() {
        let target = match old_path.parent() {
            Some(parent) => parent.join(&final_name),
            None => PathBuf::from(&final_name),
        };
        if target == old_path {
            return lock.to_dto();
        }
        let case_only = old_path
            .to_string_lossy()
            .eq_ignore_ascii_case(&target.to_string_lossy());
        if target.exists() && !case_only {
            return Err(format!("A file named \"{}\" already exists", final_name));
        }
        std::fs::rename(&old_path, &target).map_err(|e| format!("Could not rename file: {e}"))?;
        lock.current_path = Some(target);
        lock.custom_name = None;
    } else {
        lock.custom_name = Some(final_name);
    }

    lock.to_dto()
}
