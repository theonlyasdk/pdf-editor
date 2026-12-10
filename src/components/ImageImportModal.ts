import { Images, X } from "lucide";
import { Backend, type ImagePdfSource, type ImagePlacement } from "../ipc/backend";
import { editorState } from "../state/editorState";
import { toast } from "./Toast";
import { confirmUnsavedChanges, runDocumentAction } from "./UnsavedGuard";
import { icon } from "./ui/icon";

function chooseImagePlacement(count: number): Promise<ImagePlacement | null> {
  const dialog = document.createElement("dialog");
  dialog.className = "editor-modal image-import-modal";
  dialog.setAttribute("aria-labelledby", "image-import-title");
  dialog.innerHTML = `
    <form method="dialog" class="editor-modal-card">
      <header class="editor-modal-header">
        <div class="editor-modal-title-wrap">
          ${icon(Images, 18)}
          <h2 id="image-import-title">Create PDF from images</h2>
        </div>
        <button type="button" class="ui-button ui-button--tool" data-close aria-label="Close">${icon(X)}</button>
      </header>
      <div class="editor-modal-body">
        <p class="image-import-description">${count} ${count === 1 ? "image" : "images"} · One image per US Letter page</p>
        <fieldset class="image-import-options">
          <legend>Image placement</legend>
          <label class="ui-check">
            <input type="radio" name="placement" value="center">
            <span><strong>Center</strong><small>Keep the original size when it fits.</small></span>
          </label>
          <label class="ui-check">
            <input type="radio" name="placement" value="fit" checked autofocus>
            <span><strong>Fit</strong><small>Fill as much of the page as possible while keeping proportions.</small></span>
          </label>
          <label class="ui-check">
            <input type="radio" name="placement" value="stretch">
            <span><strong>Stretch</strong><small>Fill the entire page, adjusting proportions if needed.</small></span>
          </label>
        </fieldset>
      </div>
      <footer class="editor-modal-footer">
        <button type="button" class="ui-button ui-button--outline" data-close>Cancel</button>
        <button class="ui-button ui-button--default" value="create">Create PDF</button>
      </footer>
    </form>
  `;
  return new Promise((resolve) => {
    dialog.querySelectorAll("[data-close]").forEach((button) => {
      button.addEventListener("click", () => dialog.close());
    });
    dialog.addEventListener("close", () => {
      const placement = dialog.querySelector<HTMLInputElement>('input[name="placement"]:checked')!.value as ImagePlacement;
      dialog.remove();
      resolve(dialog.returnValue === "create" ? placement : null);
    }, { once: true });
    document.body.appendChild(dialog);
    dialog.showModal();
  });
}

export async function importDroppedImages(count: number, getSources: () => Promise<ImagePdfSource[]>): Promise<void> {
  const version = editorState.documentVersion;
  const placement = await chooseImagePlacement(count);
  if (!placement || version !== editorState.documentVersion || editorState.openingFile) return;
  await runDocumentAction(async () => {
    if (!(await confirmUnsavedChanges()) || version !== editorState.documentVersion || editorState.openingFile) return;

    editorState.setOpeningFile(count === 1 ? "1 image" : `${count} images`);
    try {
      const sources = await getSources();
      const doc = await Backend.createImagePdf(sources, placement);
      if (version === editorState.documentVersion) {
        editorState.setDocument(doc);
        toast.show({ message: `Created a PDF with ${count} ${count === 1 ? "page" : "pages"}.`, type: "success" });
      }
    } catch (error) {
      toast.show({ message: `Could not create PDF. ${String(error)}`, type: "error" });
    } finally {
      editorState.setOpeningFile(null);
    }
  });
}
