use crate::document::{CoreError, DocumentState};
use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::Path;
use tempfile::NamedTempFile;

/// Validate a temporary PDF beside the destination before atomically replacing it.
pub fn safe_save<P: AsRef<Path>>(
    doc_state: &mut DocumentState,
    target_path: P,
    make_backup: bool,
) -> Result<(), CoreError> {
    let target = target_path.as_ref();
    let parent = target
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let expected_page_count = doc_state.page_count();
    let mut temp = NamedTempFile::new_in(parent)?;
    doc_state.doc.save_to(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    let reopened = DocumentState::from_file(temp.path())?;
    if reopened.page_count() != expected_page_count {
        return Err(CoreError::ValidationFailed(format!(
            "Page count mismatch: expected {}, got {}",
            expected_page_count,
            reopened.page_count()
        )));
    }

    if make_backup {
        match File::open(target) {
            Ok(mut original) => {
                let mut backup = NamedTempFile::new_in(parent)?;
                io::copy(&mut original, backup.as_file_mut())?;
                backup.as_file().sync_all()?;
                backup
                    .persist(target.with_extension("pdf.bak"))
                    .map_err(|error| error.error)?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }

    temp.persist(target).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_original_if_backup_cannot_be_written() {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("document.pdf");
        let mut doc = DocumentState::new_blank(612.0, 792.0).unwrap();
        safe_save(&mut doc, &output, false).unwrap();
        let original = std::fs::read(&output).unwrap();

        let backup = output.with_extension("pdf.bak");
        std::fs::create_dir(&backup).unwrap();
        doc.insert_blank_page(1, 612.0, 792.0).unwrap();
        assert!(safe_save(&mut doc, &output, true).is_err());
        assert_eq!(std::fs::read(&output).unwrap(), original);
        assert_eq!(directory.path().read_dir().unwrap().count(), 2);

        std::fs::remove_dir(&backup).unwrap();
        safe_save(&mut doc, &output, true).unwrap();
        assert_eq!(DocumentState::from_file(&output).unwrap().page_count(), 2);
        assert_eq!(std::fs::read(backup).unwrap(), original);
    }
}
