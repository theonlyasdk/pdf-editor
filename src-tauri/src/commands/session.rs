use super::{DocumentDto, SharedState};
use parking_lot::Mutex;
use pdf_core::commands::CommandManager;
use pdf_core::document::DocumentState;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{Manager, State};

#[tauri::command]
pub fn reveal_in_folder(path: String) -> Result<(), String> {
    let target = PathBuf::from(&path);
    if !target.exists() {
        return Err("File does not exist on disk".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer.exe")
            .arg("/select,")
            .arg(&target)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(&target)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = target.parent().unwrap_or(&target);
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

pub struct LaunchFileState(pub Mutex<Option<String>>);

pub fn extract_launch_file_from_args<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    for raw in args.into_iter().skip(1) {
        let os: std::ffi::OsString = raw.into();
        let Some(s) = os.to_str() else {
            continue;
        };
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.starts_with('-') {
            continue;
        }
        let path = std::path::Path::new(trimmed);
        let is_pdf = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        if !is_pdf && !path.is_file() {
            continue;
        }
        if let Ok(canon) = std::fs::canonicalize(path) {
            let lossy = canon.to_string_lossy();
            let normalized = lossy.strip_prefix(r"\\?\").unwrap_or(&lossy);
            return Some(normalized.to_string());
        }
        return Some(trimmed.to_string());
    }
    None
}

#[tauri::command]
pub fn consume_launch_file(state: State<'_, LaunchFileState>) -> Option<String> {
    state.0.lock().take()
}

#[derive(Serialize, Deserialize, Clone)]
pub struct RecoveryInfoDto {
    pub original_path: Option<String>,
    pub file_name: String,
    pub saved_at_ms: u64,
}

fn recovery_dir(app: &tauri::AppHandle) -> PathBuf {
    let base = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("pdf-editor"));
    base.join("recovery")
}

pub fn clear_recovery_files(app: &tauri::AppHandle) {
    let dir = recovery_dir(app);
    let _ = std::fs::remove_file(dir.join("recovery.pdf"));
    let _ = std::fs::remove_file(dir.join("recovery.pdf.tmp"));
    let _ = std::fs::remove_file(dir.join("recovery.json"));
    let _ = std::fs::remove_file(dir.join("recovery.json.tmp"));
}

#[tauri::command]
pub fn snapshot_recovery_state(
    app: tauri::AppHandle,
    state: State<'_, SharedState>,
) -> Result<bool, String> {
    let lock = state.lock();
    if !lock.cmd_mgr.is_dirty() {
        return Ok(false);
    }
    let Some(doc) = lock.doc.as_ref() else {
        return Ok(false);
    };
    let mut snapshot = doc.clone();
    pdf_core::annotations::commit_annotations_to_pdf(&mut snapshot).map_err(|e| e.to_string())?;
    let bytes = snapshot.to_bytes().map_err(|e| e.to_string())?;

    let original_path = lock
        .current_path
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());
    let file_name = lock
        .current_path
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(ToString::to_string)
        .or_else(|| lock.custom_name.clone())
        .unwrap_or_else(|| "Untitled.pdf".to_string());
    drop(lock);

    let dir = recovery_dir(&app);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let pdf_tmp = dir.join("recovery.pdf.tmp");
    let pdf_path = dir.join("recovery.pdf");
    std::fs::write(&pdf_tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&pdf_tmp, &pdf_path).map_err(|e| e.to_string())?;

    let saved_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let meta = RecoveryInfoDto {
        original_path,
        file_name,
        saved_at_ms,
    };
    let json_bytes = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
    let json_tmp = dir.join("recovery.json.tmp");
    let json_path = dir.join("recovery.json");
    std::fs::write(&json_tmp, json_bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&json_tmp, &json_path).map_err(|e| e.to_string())?;

    Ok(true)
}

#[tauri::command]
pub fn check_recovery_state(app: tauri::AppHandle) -> Result<Option<RecoveryInfoDto>, String> {
    let dir = recovery_dir(&app);
    let pdf_path = dir.join("recovery.pdf");
    let json_path = dir.join("recovery.json");
    if !pdf_path.is_file() || !json_path.is_file() {
        return Ok(None);
    }
    let data = std::fs::read(&json_path).map_err(|e| e.to_string())?;
    let info: RecoveryInfoDto = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    Ok(Some(info))
}

#[tauri::command]
pub fn restore_recovery_state(
    app: tauri::AppHandle,
    state: State<'_, SharedState>,
) -> Result<DocumentDto, String> {
    let dir = recovery_dir(&app);
    let pdf_path = dir.join("recovery.pdf");
    let json_path = dir.join("recovery.json");
    let info: RecoveryInfoDto = std::fs::read(&json_path)
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or(RecoveryInfoDto {
            original_path: None,
            file_name: "Recovered.pdf".to_string(),
            saved_at_ms: 0,
        });

    let loaded = DocumentState::from_file(&pdf_path).map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&pdf_path).ok();
    let file_size = bytes.as_ref().map(|b| b.len() as u64).unwrap_or(0);

    let mut lock = state.lock();
    lock.doc = Some(loaded);
    lock.current_path = info.original_path.map(PathBuf::from);
    lock.custom_name = Some(info.file_name);
    lock.file_size_bytes = file_size;
    lock.cmd_mgr = CommandManager::new();
    lock.cmd_mgr.bump_revision_dirty();
    lock.reset_page_tracking(bytes);
    clear_recovery_files(&app);
    lock.to_dto()
}

#[tauri::command]
pub fn discard_recovery_state(app: tauri::AppHandle) -> Result<(), String> {
    clear_recovery_files(&app);
    Ok(())
}

#[tauri::command]
pub fn open_external_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://") && !url.starts_with("mailto:") {
        return Err("Only http/https/mailto URLs are supported".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &url])
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::extract_launch_file_from_args;

    #[test]
    fn extract_launch_file_from_args_skips_flags_and_picks_pdf() {
        assert_eq!(extract_launch_file_from_args(["pdf-editor.exe"]), None);
        assert_eq!(
            extract_launch_file_from_args(["pdf-editor.exe", "--verbose", "docs/sample.pdf"]),
            Some("docs/sample.pdf".to_string())
        );
        assert_eq!(
            extract_launch_file_from_args(["pdf-editor.exe", "--flag"]),
            None
        );
    }
}
