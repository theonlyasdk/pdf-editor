use super::{DocumentDto, SharedState};
use pdf_core::commands::SetFormFieldCommand;
use pdf_core::forms::{extract_form_fields, flatten_form_fields as core_flatten_form_fields};
use pdf_core::types::FormFieldDto;
use tauri::State;

#[tauri::command]
pub fn get_form_fields(state: State<'_, SharedState>) -> Result<Vec<FormFieldDto>, String> {
    let lock = state.lock();
    let doc = lock.doc.as_ref().ok_or("No document open")?;
    let mut fields = extract_form_fields(doc).map_err(|e| e.to_string())?;
    for field in &mut fields {
        if let Ok(page_info) = doc.get_page_info(field.page_index) {
            field.rect = page_info.pdf_rect_to_viewport(field.rect);
        }
    }
    Ok(fields)
}

#[tauri::command]
pub fn set_form_field_value(
    field_id: String,
    value: String,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let old_value = {
        let doc = lock.doc.as_ref().ok_or("No document open")?;
        extract_form_fields(doc)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|f| f.id == field_id)
            .map(|f| f.value)
            .unwrap_or_default()
    };
    let cmd = Box::new(SetFormFieldCommand {
        field_id,
        old_value,
        new_value: value,
        page_index: 0,
    });
    lock.execute_cmd(cmd).map_err(|e| e.to_string())?;
    lock.to_dto()
}

#[tauri::command]
pub fn flatten_form_fields(state: State<'_, SharedState>) -> Result<DocumentDto, String> {
    let mut lock = state.lock();
    let doc = lock.doc.as_mut().ok_or("No document open")?;
    let affected = core_flatten_form_fields(doc).map_err(|e| e.to_string())?;
    if !affected.is_empty() {
        lock.cmd_mgr.bump_revision_dirty();
        lock.bump_page_revisions(&affected);
        lock.invalidate_render_source();
    }
    lock.to_dto()
}
