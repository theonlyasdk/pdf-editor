import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { AlertTriangle, X } from "lucide";
import { STRINGS } from "../i18n/strings";
import { Backend } from "../ipc/backend";
import { editorState } from "../state/editorState";
import { openPdf, pickPdf } from "./OpenPdf";
import { toast } from "./Toast";
import { icon } from "./ui/icon";

export type UnsavedDecision = "save" | "discard" | "cancel";

let activeSave: Promise<boolean> | null = null;
let changingDocument = false;
let bypassWindowClose = false;

type SaveMode = "save" | "save-as" | "autosave";

export function saveCurrentOrSaveAs(mode: SaveMode = "save"): Promise<boolean> {
  return changingDocument ? Promise.resolve(false) : saveDocument(mode);
}

async function saveDocument(mode: SaveMode): Promise<boolean> {
  if (activeSave || editorState.openingFile) return false;
  const doc = editorState.doc;
  if (!doc) return false;
  if (mode === "autosave" && (!doc.is_dirty || !doc.file_path)) return false;
  const version = editorState.documentVersion;

  activeSave = (async () => {
    try {
      if (doc.file_path && mode !== "save-as") {
        await Backend.saveDocument(editorState.preferences.makeBackup);
        if (editorState.doc === doc) {
          doc.is_dirty = false;
          editorState.notify();
        }
        toast.show(mode === "autosave"
          ? { message: "Autosaved document.", type: "info", durationMs: 2000 }
          : { message: STRINGS.toasts.saved, type: "success" });
      } else {
        const { save } = await import("@tauri-apps/plugin-dialog");
        const target = await save({
          defaultPath: doc.file_path ?? doc.file_name,
          filters: [{ name: "PDF Document", extensions: ["pdf"] }],
        });
        if (!target || editorState.documentVersion !== version) return false;
        await Backend.saveDocumentAs(target, editorState.preferences.makeBackup);
        const updated = await Backend.getDocumentState();
        if (editorState.documentVersion !== version) return false;
        editorState.updateDocument(updated);
        toast.show({ message: STRINGS.toasts.savedAs.replace("{path}", target), type: "success" });
      }
      if (mode !== "autosave" && editorState.pendingRedactions.length) {
        toast.show({ message: "Pending redaction marks are temporary. Apply them before saving a redacted PDF.", type: "warning" });
      }
      return editorState.documentVersion === version && !editorState.doc?.is_dirty;
    } catch (err) {
      if (mode === "autosave") console.warn("Autosave failed:", err);
      else toast.show({ message: `Save failed: ${String(err)}`, type: "error" });
      return false;
    }
  })();

  try {
    return await activeSave;
  } finally {
    activeSave = null;
  }
}

export function promptUnsavedDecision(fileName: string): Promise<UnsavedDecision> {
  return new Promise((resolve) => {
    const dialog = document.createElement("dialog");
    dialog.className = "editor-modal unsaved-modal";
    dialog.setAttribute("aria-labelledby", "unsaved-modal-title");
    dialog.innerHTML = `
      <div class="editor-modal-card">
        <header class="editor-modal-header">
          <div class="editor-modal-title-wrap">
            ${icon(AlertTriangle, 18)}
            <h2 id="unsaved-modal-title">${STRINGS.dialogs.unsavedTitle}</h2>
          </div>
          <button type="button" class="ui-button ui-button--tool" data-decision="cancel" aria-label="Close">
            ${icon(X)}
          </button>
        </header>
        <div class="editor-modal-body">
          <p class="unsaved-message"></p>
        </div>
        <footer class="editor-modal-footer">
          <button type="button" class="ui-button ui-button--outline" data-decision="discard">${STRINGS.dialogs.discard}</button>
          <div class="unsaved-footer-right">
            <button type="button" class="ui-button ui-button--outline" data-decision="cancel">${STRINGS.dialogs.cancel}</button>
            <button type="button" class="ui-button ui-button--default" data-decision="save">${STRINGS.dialogs.save}</button>
          </div>
        </footer>
      </div>
    `;
    dialog.querySelector(".unsaved-message")!.textContent = STRINGS.dialogs.unsavedChanges.replace("{name}", fileName);

    const focusReturn = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    let settled = false;
    const finish = (decision: UnsavedDecision) => {
      if (settled) return;
      settled = true;
      if (dialog.open) dialog.close();
      dialog.remove();
      if (focusReturn?.isConnected) focusReturn.focus({ preventScroll: true });
      resolve(decision);
    };

    dialog.addEventListener("cancel", (e) => {
      e.preventDefault();
      finish("cancel");
    });
    dialog.addEventListener("click", (e) => {
      if (e.target === dialog) finish("cancel");
    });
    dialog.querySelectorAll<HTMLButtonElement>("[data-decision]").forEach((btn) => {
      btn.addEventListener("click", () => {
        finish((btn.dataset.decision as UnsavedDecision) ?? "cancel");
      });
    });

    document.body.appendChild(dialog);
    dialog.showModal();
    dialog.querySelector<HTMLButtonElement>('[data-decision="save"]')?.focus();
  });
}

export async function runDocumentAction(action: () => Promise<void>): Promise<void> {
  if (changingDocument || editorState.openingFile) return;
  changingDocument = true;
  try {
    await action();
  } finally {
    changingDocument = false;
  }
}

export async function confirmUnsavedChanges(): Promise<boolean> {
  if (activeSave) await activeSave;
  if (!editorState.doc?.is_dirty) return true;
  const decision = await promptUnsavedDecision(editorState.doc.file_name);
  if (decision === "discard") return true;
  if (decision === "save") return saveDocument("save");
  return false;
}

export function guardedOpenPdf(path: string): Promise<void> {
  return runDocumentAction(async () => {
    if (await confirmUnsavedChanges()) await openPdf(path);
  });
}

export function guardedPickPdf(): Promise<void> {
  return runDocumentAction(async () => {
    const path = await pickPdf();
    if (path && await confirmUnsavedChanges()) await openPdf(path);
  });
}

export function guardedNewDocument(): Promise<void> {
  return runDocumentAction(async () => {
    if (!(await confirmUnsavedChanges())) return;
    try {
      editorState.setDocument(await Backend.newDocument());
    } catch (err) {
      toast.show({ message: String(err), type: "error" });
    }
  });
}

export function guardedCloseDocument(): Promise<void> {
  return runDocumentAction(async () => {
    if (editorState.doc && await confirmUnsavedChanges()) editorState.setDocument(null);
  });
}

export function initWindowCloseGuard() {
  if (!isTauri()) {
    window.addEventListener("beforeunload", (event) => {
      if (editorState.doc?.is_dirty && !bypassWindowClose) {
        event.preventDefault();
        event.returnValue = "";
      }
    });
    return;
  }

  const win = getCurrentWindow();
  void win.onCloseRequested(async (event) => {
    if (bypassWindowClose) return;
    if (!changingDocument && !editorState.openingFile && !activeSave && !editorState.doc?.is_dirty) return;
    event.preventDefault();
    await runDocumentAction(async () => {
      if (!(await confirmUnsavedChanges())) return;
      bypassWindowClose = true;
      try {
        await win.close();
      } catch {
        await win.destroy();
      }
    });
  });
}
