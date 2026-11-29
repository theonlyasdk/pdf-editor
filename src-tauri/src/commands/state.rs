use crate::worker_pool::RenderWorkerPool;
use parking_lot::Mutex;
use pdf_core::commands::{CommandManager, CommandRenderEffect, DocumentCommand};
use pdf_core::document::{CoreError, DocumentState};
use pdf_core::renderer::PdfRenderer;
use pdf_core::types::{AnnotationDto, DocumentMetadata, PageInfo};
use pdf_core::ObjectId;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone)]
pub struct DocumentDto {
    pub file_path: Option<String>,
    pub file_name: String,
    pub page_count: usize,
    pub pages: Vec<PageInfo>,
    pub metadata: DocumentMetadata,
    pub can_undo: bool,
    pub can_redo: bool,
    pub is_dirty: bool,
    pub revision_id: u64,
    #[serde(default)]
    pub page_revisions: Vec<u64>,
    pub annotations: Vec<AnnotationDto>,
}

pub struct AppState {
    pub doc: Option<DocumentState>,
    pub current_path: Option<PathBuf>,
    pub custom_name: Option<String>,
    pub file_size_bytes: u64,
    pub cmd_mgr: CommandManager,
    pub renderer: Option<Arc<PdfRenderer>>,
    pub worker_pool: Option<Arc<RenderWorkerPool>>,
    worker_pool_attempted: bool,
    render_source: Option<(u64, u64, Arc<Vec<u8>>)>,
    pub(super) doc_uid: u64,
    next_page_uid: u64,
    next_source_id: u64,
    pub(super) page_uids: Vec<u64>,
    pub(super) page_revisions: Vec<u64>,
    page_object_ids: Vec<ObjectId>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            doc: None,
            current_path: None,
            custom_name: None,
            file_size_bytes: 0,
            cmd_mgr: CommandManager::new(),
            renderer: PdfRenderer::new().ok().map(Arc::new),
            worker_pool: None,
            worker_pool_attempted: false,
            render_source: None,
            doc_uid: 0,
            next_page_uid: 1,
            next_source_id: 1,
            page_uids: Vec::new(),
            page_revisions: Vec::new(),
            page_object_ids: Vec::new(),
        }
    }

    fn next_source_id(&mut self) -> u64 {
        let id = self.next_source_id;
        self.next_source_id += 1;
        id
    }

    pub(super) fn ensure_worker_pool(&mut self) -> Option<Arc<RenderWorkerPool>> {
        if self.worker_pool.is_none() && !self.worker_pool_attempted {
            self.worker_pool_attempted = true;
            let in_cargo_test = std::env::current_exe().ok().and_then(|p| {
                p.parent()
                    .map(|d| d.file_name() == Some(std::ffi::OsStr::new("deps")))
            }) == Some(true);
            if !in_cargo_test {
                self.worker_pool = RenderWorkerPool::spawn_default().map(Arc::new);
            }
        }
        self.worker_pool.clone()
    }

    pub(super) fn reset_page_tracking(&mut self, initial_bytes: Option<Vec<u8>>) {
        self.doc_uid += 1;
        self.page_uids.clear();
        self.page_revisions.clear();
        self.page_object_ids.clear();
        if let Some(doc) = &self.doc {
            let count = doc.page_count();
            self.page_uids.reserve(count);
            self.page_revisions.resize(count, 1);
            self.page_object_ids.reserve(count);
            for i in 0..count {
                let uid = self.next_page_uid;
                self.next_page_uid += 1;
                self.page_uids.push(uid);
                if let Ok(oid) = doc.get_page_id(i) {
                    self.page_object_ids.push(oid);
                }
            }
        }
        if let Some(bytes) = initial_bytes {
            let revision = self.cmd_mgr.revision_id();
            let source_id = self.next_source_id();
            self.render_source = Some((revision, source_id, Arc::new(bytes)));
        } else {
            self.render_source = None;
        }
    }

    pub(super) fn sync_structural_page_tracking(&mut self) {
        let Some(doc) = &self.doc else {
            self.page_uids.clear();
            self.page_revisions.clear();
            self.page_object_ids.clear();
            return;
        };
        let count = doc.page_count();
        let mut by_oid: HashMap<ObjectId, VecDeque<(u64, u64)>> = HashMap::new();
        for ((&oid, &uid), &rev) in self
            .page_object_ids
            .iter()
            .zip(&self.page_uids)
            .zip(&self.page_revisions)
        {
            by_oid.entry(oid).or_default().push_back((uid, rev));
        }

        let mut next_uids = Vec::with_capacity(count);
        let mut next_revs = Vec::with_capacity(count);
        let mut next_oids = Vec::with_capacity(count);
        for i in 0..count {
            if let Ok(oid) = doc.get_page_id(i) {
                next_oids.push(oid);
                if let Some((uid, rev)) = by_oid.get_mut(&oid).and_then(|q| q.pop_front()) {
                    next_uids.push(uid);
                    next_revs.push(rev);
                    continue;
                }
            }
            let uid = self.next_page_uid;
            self.next_page_uid += 1;
            next_uids.push(uid);
            next_revs.push(1);
        }
        self.page_uids = next_uids;
        self.page_revisions = next_revs;
        self.page_object_ids = next_oids;
    }

    pub(super) fn bump_page_revisions(&mut self, pages: &[usize]) {
        for &p in pages {
            if let Some(rev) = self.page_revisions.get_mut(p) {
                *rev += 1;
            }
        }
    }

    pub(super) fn page_render_tokens(&self) -> Vec<u64> {
        self.page_uids
            .iter()
            .zip(&self.page_revisions)
            .map(|(&uid, &rev)| ((uid & 0xFFFF_FFFF) << 20) | (rev & 0xF_FFFF))
            .collect()
    }

    fn apply_render_effect(&mut self, effect: CommandRenderEffect) {
        match effect {
            CommandRenderEffect::None => {}
            CommandRenderEffect::Pages(pages) => {
                self.bump_page_revisions(&pages);
                self.render_source = None;
            }
            CommandRenderEffect::Structural => {
                self.sync_structural_page_tracking();
                self.render_source = None;
            }
        }
    }

    pub(super) fn ensure_render_source(
        &mut self,
    ) -> Result<(u64, Arc<Vec<u8>>, Arc<PdfRenderer>), String> {
        let revision = self.cmd_mgr.revision_id();
        let needs_rebuild = self
            .render_source
            .as_ref()
            .is_none_or(|(rev, _, _)| *rev != revision);
        if needs_rebuild {
            let mut doc = self.doc.as_ref().ok_or("No document open")?.clone();
            pdf_core::annotations::commit_annotations_to_pdf(&mut doc)
                .map_err(|e| e.to_string())?;
            let bytes = doc.to_bytes().map_err(|e| e.to_string())?;
            let source_id = self.next_source_id();
            self.render_source = Some((revision, source_id, Arc::new(bytes)));
        }
        let (_, source_id, bytes) = self.render_source.as_ref().ok_or("No document open")?;
        let renderer = self
            .renderer
            .as_ref()
            .ok_or("Renderer not initialized")?
            .clone();
        Ok((*source_id, Arc::clone(bytes), renderer))
    }

    pub(super) fn invalidate_render_source(&mut self) {
        self.render_source = None;
    }

    pub fn clear_for_exit(&mut self) {
        self.doc = None;
        self.current_path = None;
        self.custom_name = None;
        self.file_size_bytes = 0;
        self.cmd_mgr = CommandManager::new();
        self.render_source = None;
        self.page_uids.clear();
        self.page_revisions.clear();
        self.page_object_ids.clear();
        if let Some(pool) = self.worker_pool.take() {
            pool.shutdown();
        }
        if let Some(renderer) = self.renderer.take() {
            renderer.clear_cache();
        }
    }

    pub fn execute_cmd(&mut self, cmd: Box<dyn DocumentCommand>) -> Result<(), CoreError> {
        let effect = {
            let doc = self
                .doc
                .as_mut()
                .ok_or_else(|| CoreError::InvalidOperation("No document open".into()))?;
            self.cmd_mgr.execute_tracked(doc, cmd)?
        };
        self.apply_render_effect(effect);
        Ok(())
    }

    pub fn undo_cmd(&mut self) -> Result<Option<String>, CoreError> {
        let res = {
            let doc = self
                .doc
                .as_mut()
                .ok_or_else(|| CoreError::InvalidOperation("No document open".into()))?;
            self.cmd_mgr.undo_tracked(doc)?
        };
        if let Some((desc, effect)) = res {
            self.apply_render_effect(effect);
            Ok(Some(desc))
        } else {
            Ok(None)
        }
    }

    pub fn redo_cmd(&mut self) -> Result<Option<String>, CoreError> {
        let res = {
            let doc = self
                .doc
                .as_mut()
                .ok_or_else(|| CoreError::InvalidOperation("No document open".into()))?;
            self.cmd_mgr.redo_tracked(doc)?
        };
        if let Some((desc, effect)) = res {
            self.apply_render_effect(effect);
            Ok(Some(desc))
        } else {
            Ok(None)
        }
    }

    pub fn to_dto(&self) -> Result<DocumentDto, String> {
        let doc = self.doc.as_ref().ok_or("No document open")?;
        let labels = doc.get_page_labels();
        let mut pages = Vec::new();
        for i in 0..doc.page_count() {
            let mut info = doc.get_page_info(i).map_err(|e| e.to_string())?;
            info.label = labels.get(i).cloned().flatten();
            pages.push(info);
        }

        let file_name = self
            .current_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(ToString::to_string)
            .or_else(|| self.custom_name.clone())
            .unwrap_or_else(|| "Untitled.pdf".to_string());

        let path_str = self
            .current_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string());

        let annotations = pages
            .iter()
            .flat_map(|page| {
                doc.annotations
                    .get(&page.index)
                    .into_iter()
                    .flatten()
                    .map(|annotation| {
                        let mut annotation = annotation.clone();
                        annotation.rect = page.pdf_rect_to_viewport(annotation.rect);
                        if let Some(points) = &mut annotation.points {
                            for point in points.iter_mut().flatten() {
                                *point = page.pdf_point_to_viewport(point.clone());
                            }
                        }
                        annotation
                    })
            })
            .collect();

        Ok(DocumentDto {
            file_path: path_str,
            file_name,
            page_count: pages.len(),
            pages,
            annotations,
            metadata: doc.get_metadata(self.file_size_bytes),
            can_undo: self.cmd_mgr.can_undo(),
            can_redo: self.cmd_mgr.can_redo(),
            is_dirty: self.cmd_mgr.is_dirty(),
            revision_id: self.cmd_mgr.revision_id(),
            page_revisions: self.page_render_tokens(),
        })
    }
}

pub type SharedState = Arc<Mutex<AppState>>;

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdf_core::commands::{AddAnnotationCommand, ReorderPagesCommand, UpdateMetadataCommand};
    use pdf_core::types::{AnnotationType, DocumentMetadataUpdate, PageBox};

    #[test]
    fn page_render_tokens_invalidate_only_affected_pages_and_preserve_on_reorder() {
        let mut doc = DocumentState::new_blank(612.0, 792.0).unwrap();
        doc.insert_blank_page(1, 612.0, 792.0).unwrap();
        doc.insert_blank_page(2, 612.0, 792.0).unwrap();
        let bytes = doc.to_bytes().unwrap();

        let mut state = AppState::new();
        state.doc = Some(doc);
        state.reset_page_tracking(Some(bytes));

        let initial_tokens = state.page_render_tokens();
        assert_eq!(initial_tokens.len(), 3);
        assert!(state.render_source.is_some());

        // Metadata update should not change page tokens or invalidate render_source
        state
            .execute_cmd(Box::new(UpdateMetadataCommand::new(
                DocumentMetadataUpdate {
                    title: Some("Fast".into()),
                    ..Default::default()
                },
            )))
            .unwrap();
        assert_eq!(state.page_render_tokens(), initial_tokens);
        assert!(state.render_source.is_some());

        // Annotating page 1 only bumps page 1's token
        let annot = AnnotationDto {
            id: "a1".into(),
            page_index: 1,
            annot_type: AnnotationType::Square,
            rect: PageBox::new(10.0, 10.0, 50.0, 50.0),
            color: "#ff0000".into(),
            fill_color: None,
            stroke_width: 2.0,
            opacity: 1.0,
            text: None,
            font_size: None,
            font_family: None,
            points: None,
            author: None,
            modified_date: None,
            locked: false,
            image_base64: None,
        };
        state
            .execute_cmd(Box::new(AddAnnotationCommand {
                page_index: 1,
                annotation: annot,
            }))
            .unwrap();
        let after_annot = state.page_render_tokens();
        assert_eq!(after_annot[0], initial_tokens[0]);
        assert_ne!(after_annot[1], initial_tokens[1]);
        assert_eq!(after_annot[2], initial_tokens[2]);

        // Reordering [2, 0, 1] preserves exact page tokens in their new positions
        let doc_ref = state.doc.as_ref().unwrap();
        let prev_ids: Vec<_> = (0..3).map(|i| doc_ref.get_page_id(i).unwrap()).collect();
        let new_ids = vec![prev_ids[2], prev_ids[0], prev_ids[1]];
        state
            .execute_cmd(Box::new(ReorderPagesCommand {
                previous_ids: prev_ids,
                new_ids,
            }))
            .unwrap();
        let after_reorder = state.page_render_tokens();
        assert_eq!(
            after_reorder,
            vec![after_annot[2], after_annot[0], after_annot[1]]
        );

        state.clear_for_exit();
        assert!(state.doc.is_none());
        assert!(state.page_uids.is_empty());
    }
}
