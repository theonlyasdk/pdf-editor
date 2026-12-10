import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { guardedOpenPdf, guardedPickPdf, saveCurrentOrSaveAs } from "../../src/components/UnsavedGuard";
import { openPdf, pickPdf } from "../../src/components/OpenPdf";
import { Backend } from "../../src/ipc/backend";
import { editorState } from "../../src/state/editorState";
import type { DocumentDto } from "../../src/types/editor";

vi.mock("../../src/components/OpenPdf", () => ({ openPdf: vi.fn(), pickPdf: vi.fn() }));
vi.mock("../../src/components/Toast", () => ({ toast: { show: vi.fn() } }));

function makeDocument(dirty: boolean, revision = 1): DocumentDto {
  return {
    file_path: "C:/synthetic.pdf",
    file_name: "synthetic.pdf",
    page_count: 1,
    pages: [{ index: 0, width: 612, height: 792, rotation: 0, media_box: { x: 0, y: 0, width: 612, height: 792 } }],
    metadata: { page_count: 1, file_size_bytes: 0, is_encrypted: false },
    can_undo: dirty,
    can_redo: false,
    is_dirty: dirty,
    revision_id: revision,
  };
}

describe("document transitions and saves", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    editorState.setDocument(makeDocument(true));
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("keeps edits made while a save is completing dirty and ignores a duplicate save", async () => {
    let finish!: () => void;
    const ipc = vi.spyOn(Backend, "saveDocument").mockImplementation(() => new Promise<void>(resolve => { finish = resolve; }));
    const saving = saveCurrentOrSaveAs();
    expect(await saveCurrentOrSaveAs()).toBe(false);
    editorState.updateDocument(makeDocument(true, 2));
    finish();
    expect(await saving).toBe(false);
    expect(editorState.doc).toMatchObject({ revision_id: 2, is_dirty: true });
    expect(ipc).toHaveBeenCalledTimes(1);
  });

  it("waits for a save before replacing the document and admits one replacement", async () => {
    let finish!: () => void;
    vi.spyOn(Backend, "saveDocument").mockImplementation(() => new Promise<void>(resolve => { finish = resolve; }));
    const saving = saveCurrentOrSaveAs();
    const opening = guardedOpenPdf("first.pdf");
    await guardedOpenPdf("second.pdf");
    expect(openPdf).not.toHaveBeenCalled();
    finish();
    expect(await saving).toBe(true);
    await opening;
    expect(openPdf).toHaveBeenCalledExactlyOnceWith("first.pdf");
    expect(editorState.doc?.is_dirty).toBe(false);
  });

  it("skips the unsaved prompt if the file picker is cancelled", async () => {
    vi.mocked(pickPdf).mockResolvedValue(null);
    await guardedPickPdf();
    expect(pickPdf).toHaveBeenCalledOnce();
    expect(openPdf).not.toHaveBeenCalled();
    expect(editorState.doc?.is_dirty).toBe(true);
  });
});
