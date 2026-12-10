import { Backend } from "../ipc/backend";
import { editorState } from "../state/editorState";
import type { AnnotationDto } from "../types/editor";
import { requestAnnotationText, sizeTextBox } from "./drawing";
import { toast } from "./Toast";

export async function editTextAnnotation(annotation: AnnotationDto): Promise<void> {
  if (annotation.locked || document.querySelector("dialog[open]")) return;
  const version = editorState.documentVersion;
  await requestAnnotationText("Edit text", "Save text", annotation.text ?? "", async (text) => {
    if (text === annotation.text) return;
    const page = editorState.doc?.pages[annotation.page_index];
    if (!page || version !== editorState.documentVersion) throw new Error("The document changed.");
    const rect = sizeTextBox(annotation.rect, page, text, annotation.font_size ?? 14);
    const updated = await Backend.updateAnnotation({ ...annotation, rect, text });
    if (version === editorState.documentVersion) editorState.updateDocument(updated);
  });
}

export async function deleteEditedAnnotation(annotation: AnnotationDto): Promise<void> {
  if (annotation.locked) return;
  const version = editorState.documentVersion;
  try {
    const updated = await Backend.deleteAnnotation(annotation.page_index, annotation.id);
    if (version === editorState.documentVersion) editorState.updateDocument(updated);
  } catch (error) {
    toast.show({ message: "Could not delete annotation: " + String(error), type: "error" });
  }
}

let applyingRedactions = false;

export async function applyMarkedRedactions(): Promise<void> {
  if (!editorState.doc || !editorState.pendingRedactions.length || applyingRedactions) return;
  const version = editorState.documentVersion;
  const items = [...editorState.pendingRedactions];
  applyingRedactions = true;
  try {
    const dialog = document.createElement("dialog");
    dialog.className = "annotation-text-dialog";
    dialog.setAttribute("aria-labelledby", "apply-redactions-title");
    dialog.innerHTML = `
      <form method="dialog">
        <h2 id="apply-redactions-title" class="font-semibold">Apply redactions permanently?</h2>
        <p>The marked content will be removed from this document and cannot be restored with Undo. Save the PDF to write the redactions to disk.</p>
        <div class="annotation-text-actions">
          <button class="ui-button ui-button--outline" value="cancel" autofocus>Cancel</button>
          <button class="ui-button ui-button--destructive" value="apply">Apply redactions</button>
        </div>
      </form>`;
    const confirmed = await new Promise<boolean>((resolve) => {
      dialog.addEventListener("close", () => {
        dialog.remove();
        resolve(dialog.returnValue === "apply");
      }, { once: true });
      document.body.append(dialog);
      dialog.showModal();
    });
    if (!confirmed || version !== editorState.documentVersion) return;
    const updated = await Backend.applyAreaRedactions(items);
    if (version === editorState.documentVersion) {
      editorState.removeAppliedRedactions(items);
      editorState.updateDocument(updated);
      document.getElementById("canvas-viewport")?.focus({ preventScroll: true });
      toast.show({ message: "Redactions applied. Save the PDF to write them to disk.", type: "success" });
    }
  } catch (error) {
    toast.show({ message: "Could not apply redactions: " + String(error), type: "error" });
  } finally {
    applyingRedactions = false;
  }
}

export function initEditingActions(element: HTMLElement): void {
  const hint = element.querySelector<HTMLElement>("[role=status]")!;
  const edit = element.querySelector<HTMLButtonElement>("#edit-selected-text")!;
  const removeText = element.querySelector<HTMLButtonElement>("#delete-selected-text")!;
  const removeMark = element.querySelector<HTMLButtonElement>("#remove-selected-mark")!;
  const apply = element.querySelector<HTMLButtonElement>("#apply-pending-marks")!;

  const selectedText = () => editorState.activeTool === "select"
    ? editorState.doc?.annotations?.find((item) => item.annot_type === "FreeText" && item.id === editorState.selectedAnnotationId)
    : undefined;

  edit.addEventListener("click", () => {
    const text = selectedText();
    if (text) void editTextAnnotation(text);
  });
  removeText.addEventListener("click", async () => {
    const text = selectedText();
    if (text) await deleteEditedAnnotation(text);
    if (removeText.hidden) document.getElementById("canvas-viewport")?.focus({ preventScroll: true });
  });
  removeMark.addEventListener("click", () => {
    const index = editorState.pendingRedactions.indexOf(editorState.selectedPendingRedaction!);
    if (index >= 0) editorState.removePendingRedaction(index);
    (apply.hidden ? document.getElementById("canvas-viewport") : apply)?.focus({ preventScroll: true });
  });
  apply.addEventListener("click", () => void applyMarkedRedactions());

  const render = () => {
    const tool = editorState.activeTool;
    const text = selectedText();
    const showMarks = tool === "trueRedact" || (tool === "select" && !!editorState.selectedPendingRedaction);
    const selectedMark = showMarks && !!editorState.selectedPendingRedaction;
    const count = editorState.pendingRedactions.length;
    const message = text
      ? text.locked ? "Text selected. Unlock it in Properties to make changes." : "Text selected. Drag it on the page to move it."
      : showMarks
        ? count ? "Pending marks can be removed. Apply redactions, then save the PDF." : "Drag over the content to mark it for redaction."
        : tool === "freeText" ? "Click the page to place text, or focus the page and press Enter."
        : tool === "stickyNote" ? "Click where you want to leave a note."
        : tool === "coverErase" ? "Drag to cover an area. Redact removes the underlying content."
        : "";
    element.hidden = !editorState.doc || !message;
    if (hint.textContent !== message) hint.textContent = message;
    edit.hidden = removeText.hidden = !text;
    edit.disabled = removeText.disabled = !!text?.locked;
    removeMark.hidden = !selectedMark;
    apply.hidden = !showMarks || count === 0;
  };
  render();
  editorState.subscribe(render);
}
