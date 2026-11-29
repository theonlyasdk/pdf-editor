import { SlidersHorizontal, X } from "lucide";
import { Backend, type PageFilter } from "../ipc/backend";
import { editorState } from "../state/editorState";
import { resolvePageSelection, type PageScopeMode } from "./MergeSplitModal";
import { toast } from "./Toast";
import { icon } from "./ui/icon";

type FilterKind = PageFilter["kind"];
type Adjustment = { label: string; min: number; max: number; step?: number; initial: number };

const FILTERS: Record<FilterKind, { label: string; adjustment?: Adjustment }> = {
  threshold: { label: "Threshold (black and white)", adjustment: { label: "Threshold level", min: 0, max: 255, initial: 128 } },
  grayscale: { label: "Grayscale" },
  invert: { label: "Invert colors" },
  brightness: { label: "Brightness", adjustment: { label: "Brightness", min: -100, max: 100, initial: 15 } },
  contrast: { label: "Contrast", adjustment: { label: "Contrast", min: -100, max: 100, initial: 25 } },
  saturation: { label: "Saturation", adjustment: { label: "Saturation", min: -100, max: 100, initial: 30 } },
  gamma: { label: "Gamma", adjustment: { label: "Gamma", min: 0.2, max: 3, step: 0.05, initial: 1.25 } },
  sepia: { label: "Sepia", adjustment: { label: "Strength", min: 0, max: 100, initial: 80 } },
  temperature: { label: "Color temperature", adjustment: { label: "Temperature (cool to warm)", min: -100, max: 100, initial: 35 } },
  posterize: { label: "Posterize", adjustment: { label: "Levels per channel", min: 2, max: 16, initial: 4 } },
  clean_background: { label: "Clean background", adjustment: { label: "White point", min: 128, max: 255, initial: 224 } },
  sharpen: { label: "Sharpen", adjustment: { label: "Strength", min: 0, max: 100, initial: 50 } },
  despeckle: { label: "Despeckle", adjustment: { label: "Strength", min: 0, max: 100, initial: 100 } },
};

export class PageFiltersModalView {
  private dialog = document.createElement("dialog");
  private form: HTMLFormElement;
  private controls: HTMLFieldSetElement;
  private filterSelect: HTMLSelectElement;
  private scopeSelect: HTMLSelectElement;
  private range: HTMLInputElement;
  private adjustmentField: HTMLElement;
  private adjustmentLabel: HTMLLabelElement;
  private levelSlider: HTMLInputElement;
  private levelNumber: HTMLInputElement;
  private thresholdOptions: HTMLElement;
  private adjustments = new Map<FilterKind, number>();
  private inverted: HTMLInputElement;
  private original: HTMLInputElement;
  private previewPage: HTMLInputElement;
  private preview: HTMLImageElement;
  private previewStatus: HTMLElement;
  private error: HTMLElement;
  private submit: HTMLButtonElement;
  private busy = false;
  private timer = 0;
  private previewRequest = 0;
  private previewUrl: string | null = null;
  private documentVersion = 0;
  private revision = 0;

  constructor() {
    this.dialog.className = "editor-modal page-filters-modal";
    this.dialog.setAttribute("aria-labelledby", "page-filters-title");
    this.dialog.innerHTML = `
      <form class="editor-modal-card">
        <header class="editor-modal-header">
          <div class="editor-modal-title-wrap">
            ${icon(SlidersHorizontal, 18)}
            <h2 id="page-filters-title">Page filters</h2>
          </div>
          <button type="button" class="ui-button ui-button--tool" data-close aria-label="Close">${icon(X)}</button>
        </header>
        <div class="editor-modal-body">
          <fieldset class="page-filters-controls" aria-label="Filter settings">
            <div class="page-filter-field">
              <label for="page-filter-kind">Filter</label>
              <select class="ui-input" id="page-filter-kind" aria-label="Filter">
                ${Object.entries(FILTERS).map(([kind, { label }]) => `<option value="${kind}">${label}</option>`).join("")}
              </select>
            </div>
            <div data-adjustment class="page-filter-field">
              <label for="page-filter-level"></label>
              <div class="page-filter-level-row">
                <input id="page-filter-level" class="ui-slider" type="range">
                <input id="page-filter-level-number" class="ui-input" type="number" required>
              </div>
              <div data-threshold-options>
                <label class="ui-check"><input id="page-filter-inverted" type="checkbox">Invert black and white</label>
              </div>
            </div>
            <div class="page-filter-field">
              <label for="page-filter-scope">Apply to</label>
              <select class="ui-input" id="page-filter-scope" aria-label="Apply to">
                <option value="current">Current page</option>
                <option value="selected">Selected pages</option>
                <option value="all">All pages</option>
                <option value="range">Page range</option>
              </select>
            </div>
            <label class="page-filter-field" data-range hidden>Page range
              <input class="ui-input" id="page-filter-range" placeholder="e.g. 1-5, 8, odd">
            </label>
            <p class="page-filter-hint">Applying a filter turns the affected pages into images. It flattens text, links, forms, and annotations.</p>
          </fieldset>
          <section class="page-filter-preview" aria-label="Preview">
            <div class="page-filter-preview-controls">
              <label for="page-filter-preview-page">Preview page</label>
              <input id="page-filter-preview-page" type="number" class="ui-input" min="1" step="1" required>
              <label class="ui-check"><input id="page-filter-original" type="checkbox">Show original</label>
            </div>
            <div class="page-filter-preview-surface">
              <img alt="Page filter preview" hidden>
              <p role="status"></p>
            </div>
          </section>
          <p class="ui-alert ui-alert--destructive page-filter-error" role="alert" hidden></p>
        </div>
        <footer class="editor-modal-footer">
          <button type="button" class="ui-button ui-button--outline" data-close>Cancel</button>
          <button type="submit" class="ui-button ui-button--default">Apply filter</button>
        </footer>
      </form>
    `;
    document.body.appendChild(this.dialog);
    this.form = this.dialog.querySelector("form")!;
    this.controls = this.dialog.querySelector("fieldset")!;
    this.filterSelect = this.dialog.querySelector("#page-filter-kind")!;
    this.scopeSelect = this.dialog.querySelector("#page-filter-scope")!;
    this.range = this.dialog.querySelector("#page-filter-range")!;
    this.adjustmentField = this.dialog.querySelector("[data-adjustment]")!;
    this.adjustmentLabel = this.dialog.querySelector('label[for="page-filter-level"]')!;
    this.levelSlider = this.dialog.querySelector("#page-filter-level")!;
    this.levelNumber = this.dialog.querySelector("#page-filter-level-number")!;
    this.thresholdOptions = this.dialog.querySelector("[data-threshold-options]")!;
    this.inverted = this.dialog.querySelector("#page-filter-inverted")!;
    this.original = this.dialog.querySelector("#page-filter-original")!;
    this.previewPage = this.dialog.querySelector("#page-filter-preview-page")!;
    this.preview = this.dialog.querySelector("img")!;
    this.previewStatus = this.dialog.querySelector("[role=status]")!;
    this.error = this.dialog.querySelector("[role=alert]")!;
    this.submit = this.dialog.querySelector("[type=submit]")!;

    window.addEventListener("open-page-filters", () => this.open());
    this.dialog.querySelectorAll("[data-close]").forEach((button) => {
      button.addEventListener("click", () => { if (!this.busy) this.dialog.close(); });
    });
    this.dialog.addEventListener("cancel", (event) => { if (this.busy) event.preventDefault(); });
    this.dialog.addEventListener("close", () => this.clearPreview());
    this.filterSelect.addEventListener("change", () => {
      this.updateFilterControls();
      this.schedulePreview();
    });
    this.scopeSelect.addEventListener("change", () => {
      this.updateScopeControls();
      if (this.scopeSelect.value === "current") this.previewPage.value = String(editorState.currentPage + 1);
      if (this.scopeSelect.value === "selected" && !editorState.selectedPages.has(this.previewPage.valueAsNumber - 1)) {
        this.previewPage.value = String(Math.min(...editorState.selectedPages) + 1);
      }
      this.schedulePreview();
    });
    this.levelSlider.addEventListener("input", () => {
      this.levelNumber.value = this.levelSlider.value;
      this.saveAdjustment();
    });
    this.levelNumber.addEventListener("input", () => {
      if (this.levelNumber.validity.valid) {
        this.levelSlider.value = this.levelNumber.value;
        this.saveAdjustment();
      }
    });
    for (const input of [this.inverted, this.original, this.previewPage]) {
      input.addEventListener("input", () => this.schedulePreview());
    }
    this.form.addEventListener("submit", (event) => {
      event.preventDefault();
      void this.apply();
    });
    editorState.subscribe(() => {
      if (!this.dialog.open || this.busy) return;
      if (!this.isSameDocument() || editorState.openingFile) this.dialog.close();
    });
  }

  private open() {
    const doc = editorState.doc;
    if (!doc?.page_count || editorState.openingFile || this.dialog.open) return;
    this.documentVersion = editorState.documentVersion;
    this.revision = doc.revision_id;
    this.filterSelect.value = "threshold";
    this.adjustments.clear();
    this.inverted.checked = this.original.checked = false;
    const selected = editorState.selectedPages;
    this.scopeSelect.options[1].disabled = selected.size === 0;
    this.scopeSelect.options[1].textContent = selected.size ? `Selected pages (${selected.size})` : "Selected pages";
    this.scopeSelect.value = selected.size > 1 ? "selected" : "current";
    const previewIndex = selected.size > 1 && !selected.has(editorState.currentPage)
      ? Math.min(...selected)
      : editorState.currentPage;
    this.previewPage.max = String(doc.page_count);
    this.previewPage.value = String(previewIndex + 1);
    this.range.value = "";
    this.updateFilterControls();
    this.updateScopeControls();
    this.setError("");
    this.dialog.showModal();
    this.schedulePreview();
  }

  private isSameDocument() {
    return this.documentVersion === editorState.documentVersion && this.revision === editorState.doc?.revision_id;
  }

  private updateFilterControls() {
    const kind = this.filterSelect.value as FilterKind;
    const { adjustment } = FILTERS[kind];
    this.adjustmentField.hidden = this.levelNumber.disabled = !adjustment;
    this.thresholdOptions.hidden = kind !== "threshold";
    if (!adjustment) return;
    this.adjustmentLabel.textContent = adjustment.label;
    this.levelNumber.setAttribute("aria-label", `${adjustment.label} value`);
    for (const input of [this.levelSlider, this.levelNumber]) {
      input.min = String(adjustment.min);
      input.max = String(adjustment.max);
      input.step = String(adjustment.step ?? 1);
      input.value = String(this.adjustments.get(kind) ?? adjustment.initial);
    }
  }

  private saveAdjustment() {
    this.adjustments.set(this.filterSelect.value as FilterKind, this.levelSlider.valueAsNumber);
    this.schedulePreview();
  }

  private updateScopeControls() {
    const isRange = this.scopeSelect.value === "range";
    this.dialog.querySelector<HTMLElement>("[data-range]")!.hidden = !isRange;
    this.range.required = isRange;
    this.setError("");
  }

  private getFilter(): PageFilter {
    const kind = this.filterSelect.value as FilterKind;
    const value = this.levelSlider.valueAsNumber;
    if (kind === "threshold") return { kind, level: value, inverted: this.inverted.checked };
    if (kind === "grayscale" || kind === "invert") return { kind };
    return { kind, value };
  }

  private schedulePreview() {
    window.clearTimeout(this.timer);
    const request = ++this.previewRequest;
    if (!this.previewPage.validity.valid) return;
    if (this.preview.hidden) this.previewStatus.textContent = "Rendering preview…";
    this.timer = window.setTimeout(() => void this.renderPreview(request), 80);
  }

  private async renderPreview(request: number) {
    try {
      const bytes = await Backend.previewPageFilter(
        this.previewPage.valueAsNumber - 1,
        this.original.checked ? null : this.getFilter(),
      );
      if (this.previewRequest !== request || !this.dialog.open) return;
      if (this.previewUrl) URL.revokeObjectURL(this.previewUrl);
      this.previewUrl = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
      this.preview.src = this.previewUrl;
      this.preview.hidden = false;
      this.previewStatus.textContent = "";
    } catch (error) {
      if (this.previewRequest === request && this.dialog.open) {
        this.preview.hidden = true;
        this.previewStatus.textContent = `Could not preview page. ${String(error)}`;
      }
    }
  }

  private clearPreview() {
    window.clearTimeout(this.timer);
    this.previewRequest++;
    if (this.previewUrl) URL.revokeObjectURL(this.previewUrl);
    this.previewUrl = null;
    this.preview.removeAttribute("src");
    this.preview.hidden = true;
    this.previewStatus.textContent = "";
  }

  private setError(message: string) {
    this.error.textContent = message;
    this.error.hidden = !message;
  }

  private async apply() {
    const doc = editorState.doc;
    if (!doc || this.busy || !this.isSameDocument()) return;
    this.busy = true;
    this.controls.disabled = this.previewPage.disabled = this.original.disabled = this.submit.disabled = true;
    this.dialog.querySelectorAll<HTMLButtonElement>("[data-close]").forEach((button) => { button.disabled = true; });
    this.submit.textContent = "Applying…";
    this.setError("");
    try {
      const pages = await resolvePageSelection(
        this.scopeSelect.value as PageScopeMode,
        this.range.value,
        editorState.currentPage,
        editorState.selectedPages,
        doc.page_count,
      );
      if (!this.isSameDocument()) throw new Error("The document changed. Reopen Page filters.");
      const updated = await Backend.applyPageFilter(pages, this.getFilter());
      if (this.documentVersion === editorState.documentVersion) {
        editorState.updateDocument(updated);
        toast.show({ message: `Filter applied to ${pages.length} ${pages.length === 1 ? "page" : "pages"}.`, type: "success" });
      }
      this.dialog.close();
    } catch (error) {
      this.setError(error instanceof Error ? error.message : String(error));
    } finally {
      this.busy = false;
      this.controls.disabled = this.previewPage.disabled = this.original.disabled = this.submit.disabled = false;
      this.dialog.querySelectorAll<HTMLButtonElement>("[data-close]").forEach((button) => { button.disabled = false; });
      this.submit.textContent = "Apply filter";
    }
  }
}
