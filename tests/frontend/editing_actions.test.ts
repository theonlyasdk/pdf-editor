import { beforeEach, describe, expect, it } from "vitest";
import { pendingRedactionAt, sizeTextBox } from "../../src/components/drawing";
import { editorState } from "../../src/state/editorState";

describe("Text placement and pending redaction marks", () => {
  beforeEach(() => editorState.setDocument(null));

  it("keeps the enlarged text box on the page when adding or editing near an edge", () => {
    const result = sizeTextBox({ x: 590, y: 780, width: 168, height: 32 }, { width: 612, height: 792 },
      "A longer line of text for a PDF\nA second line\nA third line", 14);
    expect(result.width).toBeGreaterThan(168);
    expect(result.height).toBeGreaterThan(32);
    expect(result.x + result.width).toBeCloseTo(612);
    expect(result.y + result.height).toBeCloseTo(792);
  });

  it("selects the top pending mark on its page and preserves selection when a different mark is removed", () => {
    const rect = { x: 10, y: 20, width: 80, height: 40 };
    const first = { page_index: 0, rect };
    const otherPage = { page_index: 1, rect };
    const top = { page_index: 0, rect };
    for (const item of [first, otherPage, top]) editorState.addPendingRedaction(item);
    const hit = pendingRedactionAt(editorState.pendingRedactions, 0, { x: 24, y: 39 });
    expect(hit).toBe(top);
    expect(pendingRedactionAt(editorState.pendingRedactions, 1, { x: 24, y: 39 })).toBe(otherPage);
    expect(pendingRedactionAt(editorState.pendingRedactions, 0, { x: 100, y: 39 })).toBeUndefined();
    editorState.selectPendingRedaction(hit!);
    editorState.removePendingRedaction(0);
    expect(editorState.selectedPendingRedaction).toBe(top);
    editorState.removePendingRedaction(editorState.pendingRedactions.indexOf(top));
    expect(editorState.selectedPendingRedaction).toBeNull();
    expect(editorState.pendingRedactions).toEqual([otherPage]);
  });

  it("clears only the applied marks after a batch completes", () => {
    const rect = { x: 10, y: 20, width: 80, height: 40 };
    const applied = { page_index: 0, rect };
    const newer = { page_index: 1, rect };
    editorState.addPendingRedaction(applied);
    editorState.addPendingRedaction(newer);
    editorState.removeAppliedRedactions([applied]);
    expect(editorState.pendingRedactions).toEqual([newer]);
    expect(editorState.selectedPendingRedaction).toBe(newer);
    editorState.clearPendingRedactions();
    expect(editorState.selectedPendingRedaction).toBeNull();
  });
});
