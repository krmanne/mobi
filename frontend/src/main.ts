interface PageSize {
  width: number;
  height: number;
}

interface DocumentMetadata {
  file_path: string;
  file_name: string;
  title: string | null;
  page_count: number;
  page_sizes: PageSize[];
  sizes_exact?: boolean;
  content_hash: string;
  generation: number;
  has_unsaved_changes: boolean;
}

interface PageSizesUpdatePayload {
  generation: number;
  page_sizes: PageSize[];
}

interface HighlightsUpdatePayload {
  generation: number;
  highlights: HighlightDto[];
}

interface DocumentIdentityPayload {
  generation: number;
  content_hash: string;
  bookmarks: BookmarkEntryDto[];
  initial_position: ReadingPositionDto | null;
  history: HistoryEntryDto[];
}

interface OutlineNode {
  title: string;
  page: number;
  y_ratio: number;
  level: number;
  children: OutlineNode[];
}

interface DocumentOutline {
  source: "pdf_outline" | "auto_detected";
  items: OutlineNode[];
}

interface SingleBinding {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  key: string;
  action: ResolvedAction;
}

interface KeybindReloadReport {
  ok: boolean;
  path: string;
  rule_count: number;
  error: string | null;
  single_bindings: SingleBinding[];
}

interface ViewerSettings {
  default_zoom: number;
  min_zoom: number;
  max_zoom: number;
  zoom_step: number;
}

interface HistoryEntryDto {
  canonical_path: string;
  file_name: string;
  title: string | null;
  last_opened_at: number;
}

interface ReadingPositionDto {
  page: number;
  y_ratio: number;
  x_ratio: number;
  zoom: number;
  fit_mode: FitMode;
}

interface InitialViewerPayload {
  metadata: DocumentMetadata;
  outline: DocumentOutline;
  initial_page: number;
  has_explicit_page: boolean;
  initial_position: ReadingPositionDto | null;
  bookmarks: BookmarkEntryDto[];
  highlights: HighlightDto[];
  history: HistoryEntryDto[];
  keybind_report: KeybindReloadReport;
  settings: ViewerSettings;
}

interface SwitchDocumentPayload {
  metadata: DocumentMetadata;
  outline: DocumentOutline;
  initial_position: ReadingPositionDto | null;
  bookmarks: BookmarkEntryDto[];
  highlights: HighlightDto[];
  history: HistoryEntryDto[];
}

interface BookmarkEntryDto {
  letter: string;
  page: number;
  y_ratio: number;
  x_ratio: number;
  zoom: number;
}

interface HighlightDto {
  page: number;
  highlight_index: number;
  y_ratio: number;
  color_name: string;
  color_hex: string;
  text: string;
}

interface ReloadOutcome {
  metadata: DocumentMetadata;
  outline: DocumentOutline;
}

interface TopDownRect {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

interface TextWordSpan {
  text: string;
  line_id: number;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

interface PageTextLayout {
  page: number;
  width: number;
  height: number;
  spans: TextWordSpan[];
}

interface BookmarkPosition {
  page: number;
  y_ratio: number;
  x_ratio: number;
  zoom: number;
}

type LinkTarget =
  | { kind: "internal"; page: number; y_ratio: number }
  | { kind: "external"; url: string }
  | { kind: "named"; name: string };

interface PdfLink {
  id: number;
  page: number;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  target: LinkTarget;
}

interface PageLinksDto {
  page: number;
  width: number;
  height: number;
  links: PdfLink[];
}

type HighlightColor = "yellow" | "red" | "green" | "orange" | "blue";

type ResolvedAction =
  | { type: "toggle_invert" }
  | { type: "toggle_fullscreen" }
  | { type: "zoom_in" }
  | { type: "zoom_out" }
  | { type: "zoom_reset" }
  | { type: "fit_width" }
  | { type: "fit_height" }
  | { type: "activate_link_hints" }
  | { type: "toggle_sidebar" }
  | { type: "toggle_highlights_sidebar" }
  | { type: "toggle_bookmarks_sidebar" }
  | { type: "toggle_history_sidebar" }
  | { type: "save_document" }
  | { type: "quit" }
  | { type: "cancel" }
  | { type: "scroll_down" }
  | { type: "scroll_up" }
  | { type: "scroll_page_down" }
  | { type: "scroll_page_up" }
  | { type: "page_next" }
  | { type: "page_prev" }
  | { type: "goto_top" }
  | { type: "goto_bottom" }
  | { type: "highlight"; arg: HighlightColor }
  | { type: "set_bookmark"; arg: string }
  | { type: "jump_bookmark"; arg: string };

type DispatchResult =
  | { status: "matched"; action: ResolvedAction }
  | { status: "pending"; prefix: string }
  | { status: "no_match" };

declare global {
  interface Window {
    __TAURI__: {
      core: {
        invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
      };
      event: {
        listen<T = unknown>(
          event: string,
          handler: (ev: { payload: T }) => void
        ): Promise<() => void>;
      };
    };
  }
}

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const CONTAINER_TOP_PAD = 18;
const CONTAINER_SIDE_PAD = 24;
const PAGE_GAP = 14;
const TILED_RENDER_BYTE_THRESHOLD = 12 * 1024 * 1024;
const TILE_SIZE_PX = 1024;
const MAX_RASTER_DIM_PX = 32768;

type FitMode = "none" | "width" | "height";

interface PageSlotState {
  index: number;
  element: HTMLDivElement;
  canvas: HTMLImageElement | null;
  pendingImg: HTMLImageElement | null;
  tileLayer: HTMLDivElement | null;
  tiledKey: string;
  tilesRequested: Set<string>;
  activeRenderPromise: Promise<void> | null;
  textLayer: HTMLDivElement | null;
  linkLayer: HTMLDivElement | null;
  linksData: PageLinksDto | null;
  linksDocGen: number;
  linksLoading: boolean;
  renderedScale: number;
  renderedDocGen: number;
  activeRenderGen: number;
  textLoaded: boolean;
  textLoading: boolean;
  visible: boolean;
}

interface ActiveHintEntry {
  label: string;
  link: PdfLink;
  boxEl: HTMLDivElement;
  badgeEl: HTMLDivElement;
}

class LinkHintController {
  private overlayEl = document.getElementById("hint-overlay") as HTMLDivElement;
  private active = false;
  private entries: ActiveHintEntry[] = [];
  private typed = "";

  isActive(): boolean {
    return this.active;
  }

  activate(
    visibleLinks: Array<{ link: PdfLink; clientRect: { left: number; top: number; width: number; height: number } }>,
    labels: string[],
    vpRect: DOMRect
  ): void {
    this.clear();
    if (visibleLinks.length === 0 || labels.length !== visibleLinks.length) {
      return;
    }

    const frag = document.createDocumentFragment();
    this.entries = [];

    for (let i = 0; i < visibleLinks.length; i++) {
      const { link, clientRect } = visibleLinks[i];
      const label = labels[i];

      const boxEl = document.createElement("div");
      boxEl.className = "hint-box";
      boxEl.style.left = `${clientRect.left}px`;
      boxEl.style.top = `${clientRect.top}px`;
      boxEl.style.width = `${Math.max(4, clientRect.width)}px`;
      boxEl.style.height = `${Math.max(4, clientRect.height)}px`;

      const badgeEl = document.createElement("div");
      badgeEl.className = "hint-badge";
      badgeEl.textContent = label;

      // Position hint tag just above/left of the link without overflowing the viewport.
      const badgeLeft = Math.min(Math.max(clientRect.left, vpRect.left + 4), vpRect.right - 34);
      const badgeTop = Math.max(vpRect.top + 4, clientRect.top - 16);
      badgeEl.style.left = `${badgeLeft}px`;
      badgeEl.style.top = `${badgeTop}px`;

      frag.appendChild(boxEl);
      frag.appendChild(badgeEl);
      this.entries.push({ label, link, boxEl, badgeEl });
    }

    this.overlayEl.appendChild(frag);
    this.overlayEl.classList.remove("hidden");
    this.active = true;
    this.typed = "";
  }

  /** Handle a non-modifier keydown while link-hint mode is active. */
  handleKey(e: KeyboardEvent): { outcome: "selected"; link: PdfLink } | { outcome: "pending" } | { outcome: "cancelled" } {
    if (!this.active) {
      return { outcome: "cancelled" };
    }

    if (e.ctrlKey || e.altKey || e.metaKey || e.key.length !== 1 || !/[a-zA-Z]/.test(e.key)) {
      this.clear();
      return { outcome: "cancelled" };
    }

    this.typed += e.key.toLowerCase();

    const exact = this.entries.find((item) => item.label === this.typed);
    if (exact) {
      const link = exact.link;
      this.clear();
      return { outcome: "selected", link };
    }

    const matching = this.entries.filter((item) => item.label.startsWith(this.typed));
    if (matching.length === 0) {
      this.clear();
      return { outcome: "cancelled" };
    }

    for (const item of this.entries) {
      if (item.label.startsWith(this.typed)) {
        const matchedPart = item.label.slice(0, this.typed.length);
        const restPart = item.label.slice(this.typed.length);
        item.badgeEl.innerHTML = `<span class="hint-matched">${matchedPart}</span>${restPart}`;
      } else {
        item.boxEl.classList.add("hidden");
        item.badgeEl.classList.add("hidden");
      }
    }
    return { outcome: "pending" };
  }

  clear(): void {
    if (!this.active && this.entries.length === 0) {
      return;
    }
    this.active = false;
    this.entries = [];
    this.typed = "";
    this.overlayEl.innerHTML = "";
    this.overlayEl.classList.add("hidden");
  }
}

class MobiViewer {
  private viewport = document.getElementById("viewport") as HTMLElement;
  private pagesContainer = document.getElementById("pages-container") as HTMLElement;
  private sidebar = document.getElementById("sidebar") as HTMLElement;
  private sidebarBadge = document.getElementById("sidebar-source-badge") as HTMLElement;
  private outlineTree = document.getElementById("outline-tree") as HTMLElement;
  private highlightsSidebar = document.getElementById("highlights-sidebar") as HTMLElement;
  private highlightsCountEl = document.getElementById("highlights-count") as HTMLElement;
  private highlightsListEl = document.getElementById("highlights-list") as HTMLElement;
  private bookmarksSidebar = document.getElementById("bookmarks-sidebar") as HTMLElement;
  private bookmarksCountEl = document.getElementById("bookmarks-count") as HTMLElement;
  private bookmarksListEl = document.getElementById("bookmarks-list") as HTMLElement;
  private historySidebar = document.getElementById("history-sidebar") as HTMLElement;
  private historyCountEl = document.getElementById("history-count") as HTMLElement;
  private historyListEl = document.getElementById("history-list") as HTMLElement;
  private hudSequence = document.getElementById("hud-sequence") as HTMLElement;
  private hudPage = document.getElementById("hud-page") as HTMLElement;
  private hudZoom = document.getElementById("hud-zoom") as HTMLElement;
  private hudDirty = document.getElementById("hud-dirty") as HTMLElement;
  private linkTooltipEl = document.getElementById("link-tooltip") as HTMLElement;
  private toastEl = document.getElementById("toast") as HTMLElement;
  private closeModal = document.getElementById("close-modal") as HTMLElement;

  private linkHints = new LinkHintController();
  private lastPointerPos: { x: number; y: number } | null = null;
  private pointerDownPos: { x: number; y: number } | null = null;

  private metadata!: DocumentMetadata;
  private outline!: DocumentOutline;
  private settings!: ViewerSettings;
  private bookmarks: BookmarkEntryDto[] = [];
  private highlights: HighlightDto[] = [];
  private history: HistoryEntryDto[] = [];

  private mountedSlots = new Map<number, PageSlotState>();
  private recycledSlotEls: HTMLDivElement[] = [];
  private mountedWinStart = -1;
  private mountedWinEnd = -1;
  private topSpacer: HTMLDivElement = (() => {
    const d = document.createElement("div");
    d.style.width = "1px";
    d.style.flexShrink = "0";
    d.style.display = "none";
    return d;
  })();
  private bottomSpacer: HTMLDivElement = (() => {
    const d = document.createElement("div");
    d.style.width = "1px";
    d.style.flexShrink = "0";
    d.style.display = "none";
    return d;
  })();
  private pageOffsets: Float64Array = new Float64Array(0);
  private pageHeights: Float64Array = new Float64Array(0);
  private maxPageWidthPt = 612;
  private singleBindingMap = new Map<string, ResolvedAction>();

  private scrollRenderRafId: number | null = null;
  private zoom = 1.0;
  private fitMode: FitMode = "none";
  private inverted = false;
  private sidebarVisible = false;
  private highlightsSidebarVisible = false;
  private bookmarksSidebarVisible = false;
  private historySidebarVisible = false;
  private pendingSwitchPath: string | null = null;
  private renderGen = 1;
  private sequenceActive = false;
  private toastTimer: number | null = null;
  private zoomRafId: number | null = null;
  private tileScrollRafId: number | null = null;
  private closePromptOpen = false;
  private currentPage = 0;
  private lastAnchor = { page: 0, y_ratio: 0, x_ratio: 0 };
  private hasExplicitPage = false;
  private userNavigated = false;
  private initialized = false;
  private positionSaveTimer: number | null = null;
  private lastFocusKey = "";
  private textLayoutCache = new Map<number, PageTextLayout>();
  private textHoverTimer: number | null = null;
  private textHoverPage: number | null = null;
  private pendingSelectionDrag: {
    pageIndex: number;
    startX: number;
    startY: number;
    endX: number;
    endY: number;
  } | null = null;

  async init(): Promise<void> {
    const payload = await invoke<InitialViewerPayload>("init_viewer");
    this.metadata = payload.metadata;
    this.outline = payload.outline;
    this.settings = payload.settings;
    this.hasExplicitPage = payload.has_explicit_page;
    this.userNavigated = false;
    this.bookmarks = payload.bookmarks ?? [];
    this.highlights = payload.highlights ?? [];
    this.history = payload.history ?? [];
    this.zoom = payload.settings.default_zoom;
    this.updateSingleBindingMap(payload.keybind_report.single_bindings);

    const savedPos = !payload.has_explicit_page ? payload.initial_position : null;
    if (savedPos) {
      this.fitMode = savedPos.fit_mode ?? "none";
      if (this.fitMode === "none" && Number.isFinite(savedPos.zoom)) {
        this.zoom = Math.min(
          this.settings.max_zoom,
          Math.max(this.settings.min_zoom, savedPos.zoom),
        );
      }
    }

    this.buildPageSlots();
    this.renderOutline();
    this.renderHighlightsSidebar();
    this.renderBookmarksSidebar();
    this.renderHistorySidebar();
    this.updateHud();

    const applyStartupPosition = (): void => {
      if (savedPos) {
        const clamped = this.clampSavedPosition(savedPos);
        if (this.fitMode !== "none") {
          this.applyFitMode(clamped);
        } else {
          this.scrollToPosition(clamped.page, clamped.y_ratio, clamped.x_ratio);
        }
        this.lastAnchor = clamped;
      } else if (payload.initial_page > 0) {
        const page = Math.min(payload.initial_page, Math.max(0, this.metadata.page_count - 1));
        this.scrollToPosition(page, 0, 0);
        this.lastAnchor = { page, y_ratio: 0, x_ratio: 0 };
      } else {
        this.lastAnchor = { page: 0, y_ratio: 0, x_ratio: 0 };
      }
    };

    applyStartupPosition();

    if (!payload.keybind_report.ok && payload.keybind_report.error) {
      this.showToast(`Keybind config warning: ${payload.keybind_report.error}`, "warn", 6000);
    }

    this.bindEvents();
    this.viewport.focus();

    window.requestAnimationFrame(() => {
      applyStartupPosition();
      this.initialized = true;
      this.renderVisibleAndAdjacent();
    });
  }

  private updateSingleBindingMap(bindings: SingleBinding[]): void {
    this.singleBindingMap.clear();
    for (const b of bindings) {
      const k = this.bindingLookupKey(b.ctrl, b.alt, b.shift, b.key);
      this.singleBindingMap.set(k, b.action);
    }
  }

  private bindingLookupKey(ctrl: boolean, alt: boolean, shift: boolean, rawKey: string): string {
    let key = rawKey;
    if (key === " ") key = "Space";
    if (key.length === 1 && /[a-zA-Z]/.test(key)) {
      const s = shift || /[A-Z]/.test(key);
      const c = s ? key.toUpperCase() : key.toLowerCase();
      return `${ctrl ? 1 : 0}:${alt ? 1 : 0}:${s ? 1 : 0}:${c}`;
    }
    const normShift = key.length === 1 ? false : shift;
    return `${ctrl ? 1 : 0}:${alt ? 1 : 0}:${normShift ? 1 : 0}:${key}`;
  }

  private bindEvents(): void {
    this.outlineTree.addEventListener("click", (e) => {
      const row = (e.target as HTMLElement | null)?.closest(".outline-item") as HTMLElement | null;
      if (!row?.dataset.page) return;
      const page = Number(row.dataset.page);
      const yRatio = Number(row.dataset.yRatio ?? "0");
      this.scrollToPosition(page, yRatio, 0);
      this.viewport.focus();
    });

    window.addEventListener("keydown", (e) => {
      this.onKeyDown(e);
    }, { capture: true });

    window.addEventListener("mousemove", (e) => {
      const moved =
        this.lastPointerPos === null ||
        e.clientX !== this.lastPointerPos.x ||
        e.clientY !== this.lastPointerPos.y;
      this.lastPointerPos = { x: e.clientX, y: e.clientY };
      if (moved && this.linkHints.isActive()) {
        this.cancelLinkHintMode();
      }
    }, { capture: true, passive: true });

    this.viewport.addEventListener("wheel", (e) => {
      if (this.linkHints.isActive()) {
        e.preventDefault();
        this.cancelLinkHintMode();
        return;
      }
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        const dir = e.deltaY > 0 ? "ScrollDown" : "ScrollUp";
        this.dispatchInputFast(true, e.altKey, e.shiftKey, dir);
      }
    }, { passive: false });

    this.viewport.addEventListener("scroll", () => {
      if (this.linkHints.isActive()) {
        this.cancelLinkHintMode();
      }
      if (this.textHoverTimer !== null) {
        window.clearTimeout(this.textHoverTimer);
        this.textHoverTimer = null;
        this.textHoverPage = null;
      }
      this.hideLinkTooltip();
      this.updateCurrentPageFromScroll();
      if (this.initialized) {
        this.userNavigated = true;
      }
      this.lastAnchor = this.capturePosition();
      this.scheduleSaveReadingPosition();
      if (this.initialized && this.scrollRenderRafId === null) {
        this.scrollRenderRafId = window.requestAnimationFrame(() => {
          this.scrollRenderRafId = null;
          this.renderVisibleAndAdjacent();
        });
      }
      this.scheduleVisibleTileRefresh();
    }, { passive: true });

    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") {
        void this.flushReadingPosition();
      }
    });

    window.addEventListener("beforeunload", () => {
      void this.flushReadingPosition();
    });

    window.addEventListener("resize", () => {
      if (this.linkHints.isActive()) {
        this.cancelLinkHintMode();
      }
      const anchor = this.lastAnchor;
      if (this.fitMode !== "none") {
        this.applyFitMode(anchor);
      } else {
        this.scrollToPosition(anchor.page, anchor.y_ratio, anchor.x_ratio);
        this.scheduleZoomRender();
      }
    });

    this.pagesContainer.addEventListener("mousemove", (e) => {
      if (this.pendingSelectionDrag && (e.buttons & 1) !== 0) {
        this.pendingSelectionDrag.endX = e.clientX;
        this.pendingSelectionDrag.endY = e.clientY;
        return;
      }
      if ((e.buttons & 1) !== 0) return;

      const slotEl = (e.target as HTMLElement | null)?.closest(".page-slot") as HTMLElement | null;
      const pageIdx = slotEl?.dataset.page ? Number(slotEl.dataset.page) : null;
      if (pageIdx === null || !Number.isFinite(pageIdx)) {
        if (this.textHoverTimer !== null) {
          window.clearTimeout(this.textHoverTimer);
          this.textHoverTimer = null;
          this.textHoverPage = null;
        }
        return;
      }
      const slot = this.mountedSlots.get(pageIdx);
      if (!slot || slot.textLoaded || slot.textLoading) return;
      if (this.textHoverPage === pageIdx && this.textHoverTimer !== null) return;

      if (this.textHoverTimer !== null) {
        window.clearTimeout(this.textHoverTimer);
      }
      this.textHoverPage = pageIdx;
      this.textHoverTimer = window.setTimeout(() => {
        this.textHoverTimer = null;
        this.textHoverPage = null;
        void this.ensureTextLayer(pageIdx);
      }, 45);
    }, { passive: true });

    this.pagesContainer.addEventListener("mousedown", (e) => {
      this.pointerDownPos = { x: e.clientX, y: e.clientY };
      this.pendingSelectionDrag = null;
      if (this.textHoverTimer !== null) {
        window.clearTimeout(this.textHoverTimer);
        this.textHoverTimer = null;
        this.textHoverPage = null;
      }
      const slotEl = (e.target as HTMLElement | null)?.closest(".page-slot") as HTMLElement | null;
      if (slotEl?.dataset.page) {
        const pageIdx = Number(slotEl.dataset.page);
        const slot = this.mountedSlots.get(pageIdx);
        if (e.button === 0 && slot && !slot.textLoaded) {
          this.pendingSelectionDrag = {
            pageIndex: pageIdx,
            startX: e.clientX,
            startY: e.clientY,
            endX: e.clientX,
            endY: e.clientY,
          };
        }
        void this.ensureTextLayer(pageIdx);
      }
    });

    window.addEventListener("mouseup", (e) => {
      if (this.pendingSelectionDrag && e.button === 0) {
        this.pendingSelectionDrag.endX = e.clientX;
        this.pendingSelectionDrag.endY = e.clientY;
      }
    });

    this.closeModal.querySelectorAll("button[data-action]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const action = (btn as HTMLButtonElement).dataset.action ?? "cancel";
        void this.handleCloseModalAction(action);
      });
    });

    void listen<ReloadOutcome>("pdf-reloaded", (ev) => {
      this.handlePdfReloaded(ev.payload);
    });

    void listen<DocumentOutline>("outline-updated", (ev) => {
      this.outline = ev.payload;
      this.renderOutline();
    });

    void listen<PageSizesUpdatePayload>("page-sizes-updated", (ev) => {
      this.applyPageSizesUpdate(ev.payload);
    });

    void listen<HighlightsUpdatePayload>("highlights-updated", (ev) => {
      if (
        ev.payload.generation !== this.metadata.generation ||
        this.metadata.has_unsaved_changes
      ) {
        return;
      }
      this.highlights = ev.payload.highlights ?? [];
      this.renderHighlightsSidebar();
    });

    void listen<DocumentIdentityPayload>("document-identity-updated", (ev) => {
      const p = ev.payload;
      if (p.generation !== this.metadata.generation) {
        return;
      }
      this.metadata.content_hash = p.content_hash;
      if (p.bookmarks && p.bookmarks.length > 0) {
        this.bookmarks = p.bookmarks;
        this.renderBookmarksSidebar();
      }
      if (p.history) {
        this.history = p.history;
        this.renderHistorySidebar();
      }
      if (
        !this.hasExplicitPage &&
        !this.userNavigated &&
        this.currentPage === 0 &&
        p.initial_position &&
        p.initial_position.page > 0
      ) {
        const clamped = this.clampSavedPosition(p.initial_position);
        this.fitMode = clamped.fit_mode ?? "none";
        if (this.fitMode === "none" && Number.isFinite(clamped.zoom)) {
          this.zoom = Math.min(
            this.settings.max_zoom,
            Math.max(this.settings.min_zoom, clamped.zoom),
          );
          this.recomputePageGeometry();
          for (const slot of this.mountedSlots.values()) {
            const sz = this.metadata.page_sizes[slot.index] ?? { width: 612, height: 792 };
            slot.element.style.width = `${Math.round(sz.width * this.zoom)}px`;
            slot.element.style.height = `${this.pageHeights[slot.index]}px`;
          }
        }
        if (this.fitMode !== "none") {
          this.applyFitMode(clamped);
        } else {
          this.scrollToPosition(clamped.page, clamped.y_ratio, clamped.x_ratio);
        }
        this.lastAnchor = clamped;
        this.updateHud();
        this.renderVisibleAndAdjacent();
      }
    });

    void listen<KeybindReloadReport>("keybinds-reloaded", (ev) => {
      const rep = ev.payload;
      this.updateSingleBindingMap(rep.single_bindings ?? []);
      if (rep.ok) {
        this.showToast(`Keybindings reloaded (${rep.rule_count} rules)`, "info", 2000);
      } else if (rep.error) {
        this.showToast(`Keybinds error (kept previous): ${rep.error}`, "error", 6500);
      }
    });

    void listen<string>("viewer-warning", (ev) => {
      this.showToast(ev.payload, "warn", 4000);
    });

    void listen("close-confirmation-requested", () => {
      this.openCloseModal();
    });
  }

  private onKeyDown(e: KeyboardEvent): void {
    if (this.closePromptOpen) {
      e.preventDefault();
      e.stopPropagation();
      const k = e.key.toLowerCase();
      if (k === "s" || e.key === "Enter") {
        void this.handleCloseModalAction("save");
      } else if (k === "d") {
        void this.handleCloseModalAction("discard");
      } else if (k === "c" || e.key === "Escape") {
        void this.handleCloseModalAction("cancel");
      }
      return;
    }

    if (e.key === "Control" || e.key === "Shift" || e.key === "Alt" || e.key === "Meta") {
      return;
    }

    // Link-hint mode intercepts all non-modifier keys before normal keybindings.
    if (this.linkHints.isActive()) {
      e.preventDefault();
      e.stopPropagation();
      const result = this.linkHints.handleKey(e);
      if (result.outcome === "selected") {
        void this.openPdfLink(result.link);
      }
      return;
    }

    if (e.ctrlKey && !e.altKey && e.key.toLowerCase() === "c") {
      const sel = window.getSelection();
      if (sel && !sel.isCollapsed) {
        return;
      }
    }

    // Zero-IPC fast path for unambiguous 1-step bindings when no sequence is pending.
    if (!this.sequenceActive) {
      const lookup = this.bindingLookupKey(e.ctrlKey, e.altKey, e.shiftKey, e.key);
      const fastAction = this.singleBindingMap.get(lookup);
      if (fastAction) {
        e.preventDefault();
        this.hudSequence.classList.add("hidden");
        void this.executeAction(fastAction);
        return;
      }
    }

    void this.dispatchViaBackend(e.ctrlKey, e.altKey, e.shiftKey, e.key, e);
  }

  private dispatchInputFast(ctrl: boolean, alt: boolean, shift: boolean, key: string): void {
    if (!this.sequenceActive) {
      const lookup = this.bindingLookupKey(ctrl, alt, shift, key);
      const fastAction = this.singleBindingMap.get(lookup);
      if (fastAction) {
        this.hudSequence.classList.add("hidden");
        void this.executeAction(fastAction);
        return;
      }
    }
    void this.dispatchViaBackend(ctrl, alt, shift, key, null);
  }

  private async dispatchViaBackend(
    ctrl: boolean,
    alt: boolean,
    shift: boolean,
    key: string,
    ev: KeyboardEvent | null
  ): Promise<void> {
    const res = await invoke<DispatchResult>("dispatch_key_event", {
      ctrl,
      alt,
      shift,
      key,
    });

    if (res.status === "pending") {
      ev?.preventDefault();
      this.sequenceActive = true;
      this.hudSequence.textContent = `${res.prefix} …`;
      this.hudSequence.classList.remove("hidden");
      return;
    }

    this.sequenceActive = false;
    this.hudSequence.classList.add("hidden");
    if (res.status === "matched") {
      ev?.preventDefault();
      await this.executeAction(res.action);
    }
  }

  private async executeAction(action: ResolvedAction): Promise<void> {
    switch (action.type) {
      case "toggle_invert":
        this.inverted = !this.inverted;
        this.pagesContainer.classList.toggle("inverted", this.inverted);
        break;
      case "toggle_fullscreen":
        await this.toggleFullscreen();
        break;
      case "zoom_in":
        this.fitMode = "none";
        this.setZoom(this.zoom * (1 + this.settings.zoom_step));
        break;
      case "zoom_out":
        this.fitMode = "none";
        this.setZoom(this.zoom / (1 + this.settings.zoom_step));
        break;
      case "zoom_reset":
        this.fitMode = "none";
        this.setZoom(this.settings.default_zoom);
        break;
      case "fit_width":
        this.fitMode = "width";
        this.applyFitMode(this.capturePosition());
        break;
      case "fit_height":
        this.fitMode = "height";
        this.applyFitMode(this.capturePosition());
        break;
      case "activate_link_hints":
        await this.activateLinkHintMode();
        break;
      case "toggle_sidebar":
        this.toggleSidebar();
        break;
      case "toggle_highlights_sidebar":
        await this.toggleHighlightsSidebar();
        break;
      case "toggle_bookmarks_sidebar":
        await this.toggleBookmarksSidebar();
        break;
      case "toggle_history_sidebar":
        await this.toggleHistorySidebar();
        break;
      case "save_document":
        await this.saveDocument();
        break;
      case "quit":
        if (this.positionSaveTimer !== null) {
          window.clearTimeout(this.positionSaveTimer);
          this.positionSaveTimer = null;
        }
        await invoke("request_close", {
          leavingPosition: this.initialized ? this.currentReadingPosition() : null,
        });
        break;
      case "cancel":
        window.getSelection()?.removeAllRanges();
        break;
      case "scroll_down":
        this.viewport.scrollBy({ top: 72, behavior: "smooth" });
        break;
      case "scroll_up":
        this.viewport.scrollBy({ top: -72, behavior: "smooth" });
        break;
      case "scroll_page_down":
        this.viewport.scrollBy({ top: this.viewport.clientHeight * 0.88, behavior: "smooth" });
        break;
      case "scroll_page_up":
        this.viewport.scrollBy({ top: -this.viewport.clientHeight * 0.88, behavior: "smooth" });
        break;
      case "page_next":
        this.scrollToPosition(Math.min(this.currentPage + 1, this.metadata.page_count - 1), 0, 0);
        break;
      case "page_prev":
        this.scrollToPosition(Math.max(this.currentPage - 1, 0), 0, 0);
        break;
      case "goto_top":
        this.scrollToPosition(0, 0, 0);
        break;
      case "goto_bottom":
        this.scrollToPosition(Math.max(this.metadata.page_count - 1, 0), 0.9, 0);
        break;
      case "highlight":
        await this.highlightCurrentSelection(action.arg);
        break;
      case "set_bookmark":
        await this.setBookmark(action.arg);
        break;
      case "jump_bookmark":
        await this.jumpBookmark(action.arg);
        break;
    }
  }

  private recomputePageGeometry(): void {
    const count = this.metadata.page_count;
    this.pageOffsets = new Float64Array(count);
    this.pageHeights = new Float64Array(count);
    let maxW = 0;
    let y = CONTAINER_TOP_PAD;
    for (let i = 0; i < count; i++) {
      const sz = this.metadata.page_sizes[i] ?? { width: 612, height: 792 };
      if (sz.width > maxW) maxW = sz.width;
      const h = Math.round(sz.height * this.zoom);
      this.pageOffsets[i] = y;
      this.pageHeights[i] = h;
      y += h + PAGE_GAP;
    }
    this.maxPageWidthPt = Math.max(1, maxW);
    const totalHeightPx = count > 0 ? Math.round(y - PAGE_GAP + 48) : CONTAINER_TOP_PAD;
    this.pagesContainer.style.minWidth = `${Math.round(this.maxPageWidthPt * this.zoom) + CONTAINER_SIDE_PAD * 2}px`;
    this.pagesContainer.style.minHeight = `${totalHeightPx}px`;
  }

  private createOrRecycleSlot(index: number): PageSlotState {
    const sz = this.metadata.page_sizes[index] ?? { width: 612, height: 792 };
    const el = this.recycledSlotEls.pop() ?? document.createElement("div");
    el.className = "page-slot";
    el.dataset.page = String(index);
    el.style.width = `${Math.round(sz.width * this.zoom)}px`;
    el.style.height = `${this.pageHeights[index]}px`;
    return {
      index,
      element: el,
      canvas: null,
      pendingImg: null,
      tileLayer: null,
      tiledKey: "",
      tilesRequested: new Set<string>(),
      activeRenderPromise: null,
      textLayer: null,
      linkLayer: null,
      linksData: null,
      linksDocGen: 0,
      linksLoading: false,
      renderedScale: 0,
      renderedDocGen: 0,
      activeRenderGen: 0,
      textLoaded: false,
      textLoading: false,
      visible: false,
    };
  }

  private unmountSlot(slot: PageSlotState): void {
    this.disposeSlotResources(slot);
    slot.element.remove();
    slot.visible = false;
    if (this.recycledSlotEls.length < 32) {
      this.recycledSlotEls.push(slot.element);
    }
  }

  private findVisibleRange(viewTop: number, viewBot: number): [number, number] {
    const count = this.pageOffsets.length;
    if (count === 0) return [0, -1];

    // Binary search first index whose bottom >= viewTop.
    let lo = 0;
    let hi = count - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (this.pageOffsets[mid] + this.pageHeights[mid] >= viewTop) {
        hi = mid;
      } else {
        lo = mid + 1;
      }
    }
    const visStart = lo;

    // Binary search last index whose top <= viewBot.
    lo = visStart;
    hi = count - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (this.pageOffsets[mid] <= viewBot) {
        lo = mid;
      } else {
        hi = mid - 1;
      }
    }
    return [visStart, lo];
  }

  private syncMountedWindow(visStart: number, visEnd: number): void {
    const count = this.pageOffsets.length;
    if (count === 0 || visEnd < visStart) {
      for (const slot of this.mountedSlots.values()) {
        this.unmountSlot(slot);
      }
      this.mountedSlots.clear();
      this.mountedWinStart = -1;
      this.mountedWinEnd = -1;
      this.topSpacer.style.display = "none";
      this.bottomSpacer.style.display = "none";
      return;
    }

    const OVERSCAN = 6;
    const winStart = Math.max(0, visStart - OVERSCAN);
    const winEnd = Math.min(count - 1, visEnd + OVERSCAN);

    const topH =
      winStart > 0 ? Math.max(0, this.pageOffsets[winStart] - CONTAINER_TOP_PAD - PAGE_GAP) : 0;
    if (topH > 0) {
      this.topSpacer.style.height = `${topH}px`;
      this.topSpacer.style.display = "block";
    } else {
      this.topSpacer.style.display = "none";
    }

    const lastBottom = this.pageOffsets[count - 1] + this.pageHeights[count - 1];
    const winEndBottom = this.pageOffsets[winEnd] + this.pageHeights[winEnd];
    const botH = winEnd + 1 < count ? Math.max(0, lastBottom - winEndBottom - PAGE_GAP) : 0;
    if (botH > 0) {
      this.bottomSpacer.style.height = `${botH}px`;
      this.bottomSpacer.style.display = "block";
    } else {
      this.bottomSpacer.style.display = "none";
    }

    // Evict slots outside the active virtualized window.
    for (const [idx, slot] of Array.from(this.mountedSlots.entries())) {
      if (idx < winStart || idx > winEnd) {
        this.unmountSlot(slot);
        this.mountedSlots.delete(idx);
      }
    }

    if (winStart === this.mountedWinStart && winEnd === this.mountedWinEnd) {
      return;
    }

    const rangeChangedLarge =
      this.mountedWinStart === -1 ||
      winEnd < this.mountedWinStart ||
      winStart > this.mountedWinEnd;

    if (rangeChangedLarge) {
      const frag = document.createDocumentFragment();
      for (let i = winStart; i <= winEnd; i++) {
        let slot = this.mountedSlots.get(i);
        if (!slot) {
          slot = this.createOrRecycleSlot(i);
          this.mountedSlots.set(i, slot);
        }
        frag.appendChild(slot.element);
      }
      this.bottomSpacer.before(frag);
    } else {
      // Mount prepended prefix before old winStart.
      if (winStart < this.mountedWinStart) {
        const frag = document.createDocumentFragment();
        const anchorNode = this.mountedSlots.get(this.mountedWinStart)?.element ?? this.bottomSpacer;
        for (let i = winStart; i < this.mountedWinStart; i++) {
          let slot = this.mountedSlots.get(i);
          if (!slot) {
            slot = this.createOrRecycleSlot(i);
            this.mountedSlots.set(i, slot);
          }
          frag.appendChild(slot.element);
        }
        this.pagesContainer.insertBefore(frag, anchorNode);
      }
      // Mount appended suffix after old winEnd.
      if (winEnd > this.mountedWinEnd) {
        const frag = document.createDocumentFragment();
        for (let i = this.mountedWinEnd + 1; i <= winEnd; i++) {
          let slot = this.mountedSlots.get(i);
          if (!slot) {
            slot = this.createOrRecycleSlot(i);
            this.mountedSlots.set(i, slot);
          }
          frag.appendChild(slot.element);
        }
        this.bottomSpacer.before(frag);
      }
    }

    this.mountedWinStart = winStart;
    this.mountedWinEnd = winEnd;
  }

  private buildPageSlots(): void {
    for (const slot of this.mountedSlots.values()) {
      this.unmountSlot(slot);
    }
    this.mountedSlots.clear();
    this.mountedWinStart = -1;
    this.mountedWinEnd = -1;
    this.pagesContainer.innerHTML = "";
    this.pagesContainer.appendChild(this.topSpacer);
    this.pagesContainer.appendChild(this.bottomSpacer);
    this.recomputePageGeometry();
    const [visStart, visEnd] = this.findVisibleRange(
      this.viewport.scrollTop - 400,
      this.viewport.scrollTop + this.viewport.clientHeight + 900,
    );
    this.syncMountedWindow(visStart, visEnd);
  }

  private clearSlotTiles(slot: PageSlotState): void {
    slot.tiledKey = "";
    slot.tilesRequested.clear();
    if (slot.tileLayer) {
      slot.tileLayer.querySelectorAll("img").forEach((img) => {
        img.src = "";
      });
      slot.tileLayer.remove();
      slot.tileLayer = null;
    }
  }

  private scheduleVisibleTileRefresh(): void {
    if (this.tileScrollRafId !== null) return;
    this.tileScrollRafId = window.requestAnimationFrame(() => {
      this.tileScrollRafId = null;
      const dpr = Math.min(window.devicePixelRatio || 1, 2.5);
      const targetScale = this.zoom * dpr;
      for (const slot of this.mountedSlots.values()) {
        if (!slot.visible) continue;
        const sz = this.metadata.page_sizes[slot.index] ?? { width: 612, height: 792 };
        const fullW = Math.min(MAX_RASTER_DIM_PX, Math.max(1, Math.round(sz.width * targetScale)));
        const fullH = Math.min(MAX_RASTER_DIM_PX, Math.max(1, Math.round(sz.height * targetScale)));
        if (fullW * fullH * 4 > TILED_RENDER_BYTE_THRESHOLD) {
          void this.ensurePageRendered(slot, false, slot.index === this.currentPage ? 0 : 1);
        }
      }
    });
  }

  private requestClosestFallbackCanvas(
    slot: PageSlotState,
    docGen: number,
    reqGen: number,
    targetScale: number,
    sz: PageSize,
    wPtMilli: number,
    hPtMilli: number,
    isStillCurrent: () => boolean,
  ): void {
    void invoke<number | null>("get_closest_cached_scale", {
      docGen,
      pageIndex: slot.index,
      scale: targetScale,
      widthPt: sz.width,
      heightPt: sz.height,
    })
      .then(async (fallbackScale) => {
        if (
          fallbackScale === null ||
          slot.canvas !== null ||
          !isStillCurrent() ||
          reqGen !== this.renderGen ||
          docGen !== this.metadata.generation
        ) {
          return;
        }
        const fbMicros = Math.max(1, Math.round(fallbackScale * 1_000_000));
        const fbUrl = `mobipage://localhost/p/${docGen}/${slot.index}/${fbMicros}/${wPtMilli}/${hPtMilli}/${reqGen}/0?cached_only=1`;
        const fbImg = document.createElement("img");
        fbImg.className = "page-canvas";
        fbImg.decoding = "async";
        fbImg.draggable = false;
        fbImg.src = fbUrl;
        try {
          await fbImg.decode();
        } catch {
          fbImg.src = "";
          return;
        }
        // Never allow a lower-resolution fallback to overwrite a finished exact/newer render.
        if (
          slot.canvas === null &&
          isStillCurrent() &&
          reqGen === this.renderGen &&
          docGen === this.metadata.generation &&
          (slot.visible || Math.abs(slot.index - this.currentPage) <= 1)
        ) {
          slot.element.prepend(fbImg);
          slot.canvas = fbImg;
          slot.renderedScale = fallbackScale;
          slot.renderedDocGen = docGen;
        } else {
          fbImg.src = "";
        }
      })
      .catch(() => {});
  }

  private ensureTiledPageRendered(
    slot: PageSlotState,
    targetScale: number,
    sz: PageSize,
    fullW: number,
    fullH: number,
    docGen: number,
    reqGen: number,
    scaleMicros: number,
    wPtMilli: number,
    hPtMilli: number,
    basePriority: number,
    force: boolean,
  ): Promise<void> {
    const tiledKey = `${docGen}:${reqGen}:${fullW}x${fullH}`;
    let prevLayer: HTMLDivElement | null = null;
    if (force || slot.tiledKey !== tiledKey) {
      if (slot.pendingImg) {
        slot.pendingImg.src = "";
        slot.pendingImg = null;
      }
      prevLayer = slot.tileLayer;
      const freshLayer = document.createElement("div");
      freshLayer.className = "tile-layer";
      if (slot.canvas) {
        slot.canvas.after(freshLayer);
      } else {
        slot.element.prepend(freshLayer);
      }
      slot.tileLayer = freshLayer;
      slot.tiledKey = tiledKey;
      slot.tilesRequested.clear();
    }

    if (!slot.canvas && !force) {
      this.requestClosestFallbackCanvas(
        slot,
        docGen,
        reqGen,
        targetScale,
        sz,
        wPtMilli,
        hPtMilli,
        () => slot.tiledKey === tiledKey,
      );
    }

    const layer = slot.tileLayer;
    if (!layer) return Promise.resolve();

    const cols = Math.ceil(fullW / TILE_SIZE_PX);
    const rows = Math.ceil(fullH / TILE_SIZE_PX);

    // Compute visible fraction of this slot within viewport so visible tiles take strict priority.
    const vpRect = this.viewport.getBoundingClientRect();
    const slotRect = slot.element.getBoundingClientRect();
    const slotW = Math.max(1, slotRect.width);
    const slotH = Math.max(1, slotRect.height);

    const visLeft = Math.max(0, (vpRect.left - slotRect.left) / slotW) * fullW;
    const visRight = Math.min(1, (vpRect.right - slotRect.left) / slotW) * fullW;
    const visTop = Math.max(0, (vpRect.top - slotRect.top) / slotH) * fullH;
    const visBot = Math.min(1, (vpRect.bottom - slotRect.top) / slotH) * fullH;

    let minCol = Math.max(0, Math.floor(visLeft / TILE_SIZE_PX) - 1);
    let maxCol = Math.min(cols - 1, Math.floor(Math.max(0, visRight - 1) / TILE_SIZE_PX) + 1);
    let minRow = Math.max(0, Math.floor(visTop / TILE_SIZE_PX) - 1);
    let maxRow = Math.min(rows - 1, Math.floor(Math.max(0, visBot - 1) / TILE_SIZE_PX) + 1);

    if (minCol > maxCol || minRow > maxRow) {
      minCol = 0;
      maxCol = Math.min(cols - 1, 1);
      minRow = 0;
      maxRow = Math.min(rows - 1, 1);
    }

    const visCenterX = (visLeft + visRight) * 0.5;
    const visCenterY = (visTop + visBot) * 0.5;

    interface TileJob {
      tx: number;
      ty: number;
      tw: number;
      th: number;
      prio: number;
      dist: number;
      id: string;
    }

    const jobs: TileJob[] = [];
    for (let r = minRow; r <= maxRow; r++) {
      for (let c = minCol; c <= maxCol; c++) {
        const tx = c * TILE_SIZE_PX;
        const ty = r * TILE_SIZE_PX;
        const tw = Math.min(TILE_SIZE_PX, fullW - tx);
        const th = Math.min(TILE_SIZE_PX, fullH - ty);
        const id = `${tx},${ty}`;
        if (slot.tilesRequested.has(id)) continue;
        const intersectsVp =
          tx + tw > visLeft && tx < visRight && ty + th > visTop && ty < visBot;
        const cx = tx + tw * 0.5;
        const cy = ty + th * 0.5;
        const dist = (cx - visCenterX) ** 2 + (cy - visCenterY) ** 2;
        jobs.push({
          tx,
          ty,
          tw,
          th,
          prio: intersectsVp ? basePriority : Math.min(3, basePriority + 1),
          dist,
          id,
        });
      }
    }

    jobs.sort((a, b) => a.prio - b.prio || a.dist - b.dist);

    const tilePromises = jobs.map(async (job) => {
      slot.tilesRequested.add(job.id);
      const tileImg = document.createElement("img");
      tileImg.className = "page-tile";
      tileImg.decoding = "async";
      tileImg.draggable = false;
      tileImg.style.left = `${(job.tx * 100) / fullW}%`;
      tileImg.style.top = `${(job.ty * 100) / fullH}%`;
      tileImg.style.width = `${(job.tw * 100) / fullW}%`;
      tileImg.style.height = `${(job.th * 100) / fullH}%`;
      tileImg.src = `mobipage://localhost/t/${docGen}/${slot.index}/${scaleMicros}/${wPtMilli}/${hPtMilli}/${job.tx}/${job.ty}/${job.tw}/${job.th}/${reqGen}/${job.prio}`;
      try {
        await tileImg.decode();
        if (
          slot.tiledKey !== tiledKey ||
          slot.tileLayer !== layer ||
          reqGen !== this.renderGen ||
          docGen !== this.metadata.generation
        ) {
          tileImg.src = "";
          return;
        }
        layer.appendChild(tileImg);
      } catch {
        tileImg.src = "";
        slot.tilesRequested.delete(job.id);
      }
    });

    const batch = Promise.all(tilePromises).then(() => {
      if (prevLayer) {
        prevLayer.querySelectorAll("img").forEach((img) => {
          img.src = "";
        });
        prevLayer.remove();
      }
      if (slot.tiledKey === tiledKey && reqGen === this.renderGen) {
        slot.renderedScale = targetScale;
        slot.renderedDocGen = docGen;
      }
    });
    slot.activeRenderPromise = batch;
    return batch;
  }

  private ensurePageRendered(
    slot: PageSlotState,
    force = false,
    priority = 1
  ): Promise<void> {
    const dpr = Math.min(window.devicePixelRatio || 1, 2.5);
    const targetScale = this.zoom * dpr;
    const sz = this.metadata.page_sizes[slot.index] ?? { width: 612, height: 792 };
    const fullW = Math.min(MAX_RASTER_DIM_PX, Math.max(1, Math.round(sz.width * targetScale)));
    const fullH = Math.min(MAX_RASTER_DIM_PX, Math.max(1, Math.round(sz.height * targetScale)));
    const docGen = this.metadata.generation;
    const reqGen = this.renderGen;
    const scaleMicros = Math.max(1, Math.round(targetScale * 1_000_000));
    const wPtMilli = Math.max(1, Math.round(sz.width * 1_000));
    const hPtMilli = Math.max(1, Math.round(sz.height * 1_000));

    if (fullW * fullH * 4 > TILED_RENDER_BYTE_THRESHOLD) {
      return this.ensureTiledPageRendered(
        slot,
        targetScale,
        sz,
        fullW,
        fullH,
        docGen,
        reqGen,
        scaleMicros,
        wPtMilli,
        hPtMilli,
        priority,
        force,
      );
    }

    if (
      !force &&
      slot.canvas &&
      slot.renderedDocGen === docGen &&
      Math.abs(slot.renderedScale - targetScale) < 0.005
    ) {
      if (slot.tileLayer) {
        this.clearSlotTiles(slot);
      }
      return Promise.resolve();
    }

    if (!force && slot.activeRenderGen === reqGen && slot.activeRenderPromise) {
      return slot.activeRenderPromise;
    }
    slot.activeRenderGen = reqGen;
    if (slot.pendingImg) {
      slot.pendingImg.src = "";
      slot.pendingImg = null;
    }

    const url = `mobipage://localhost/p/${docGen}/${slot.index}/${scaleMicros}/${wPtMilli}/${hPtMilli}/${reqGen}/${priority}`;

    const nextImg = document.createElement("img");
    nextImg.className = "page-canvas";
    nextImg.decoding = "async";
    nextImg.draggable = false;
    slot.pendingImg = nextImg;

    if (!slot.canvas && !force) {
      this.requestClosestFallbackCanvas(
        slot,
        docGen,
        reqGen,
        targetScale,
        sz,
        wPtMilli,
        hPtMilli,
        () => slot.pendingImg === nextImg,
      );
    }

    const task = (async () => {
      try {
        nextImg.src = url;
        await nextImg.decode();

        const nearViewport = slot.visible || Math.abs(slot.index - this.currentPage) <= 1;
        if (slot.pendingImg !== nextImg || reqGen !== this.renderGen || (!nearViewport && !force)) {
          nextImg.src = "";
          if (slot.pendingImg === nextImg) {
            slot.pendingImg = null;
          }
          if (slot.activeRenderGen === reqGen) {
            slot.activeRenderGen = 0;
          }
          return;
        }
        slot.pendingImg = null;

        this.clearSlotTiles(slot);
        const prevImg = slot.canvas;
        slot.element.prepend(nextImg);
        if (prevImg && prevImg !== nextImg) {
          prevImg.src = "";
          prevImg.remove();
        }
        slot.canvas = nextImg;
        slot.renderedScale = targetScale;
        slot.renderedDocGen = this.metadata.generation;
      } catch {
        if (slot.pendingImg === nextImg) {
          slot.pendingImg = null;
        }
        if (slot.activeRenderGen === reqGen) {
          slot.activeRenderGen = 0;
        }
      } finally {
        if (slot.activeRenderPromise === task) {
          slot.activeRenderPromise = null;
        }
      }
    })();

    slot.activeRenderPromise = task;
    return task;
  }

  private renderVisibleAndAdjacent(): void {
    const viewTop = this.viewport.scrollTop - 400;
    const viewBot = this.viewport.scrollTop + this.viewport.clientHeight + 900;
    const [visStart, visEnd] = this.findVisibleRange(viewTop, viewBot);
    this.syncMountedWindow(visStart, visEnd);

    const visibleSlots: PageSlotState[] = [];
    for (const slot of this.mountedSlots.values()) {
      if (slot.index >= visStart && slot.index <= visEnd) {
        slot.visible = true;
        visibleSlots.push(slot);
      } else {
        slot.visible = false;
        this.releaseOffscreenResources(slot);
      }
    }

    // Center-out visible order: currentPage, currentPage - 1, currentPage + 1, ...
    visibleSlots.sort((a, b) => {
      const da = Math.abs(a.index - this.currentPage);
      const db = Math.abs(b.index - this.currentPage);
      if (da !== db) return da - db;
      return (a.index > this.currentPage ? 1 : 0) - (b.index > this.currentPage ? 1 : 0);
    });
    for (const slot of visibleSlots) {
      const prio = slot.index === this.currentPage ? 0 : 1;
      void this.ensurePageRendered(slot, false, prio).then(() => {
        if (slot.visible) {
          void this.ensureLinkLayer(slot.index);
        }
      });
    }

    // Immediate alternating adjacent prefetch (left before right) if not already in viewport.
    for (const idx of [this.currentPage - 1, this.currentPage + 1]) {
      const adj = this.mountedSlots.get(idx);
      if (adj && !adj.visible) {
        void this.ensurePageRendered(adj, false, 2);
      }
    }

    this.syncRenderFocus(this.currentPage);
  }

  private targetRenderScale(): number {
    const dpr = Math.min(window.devicePixelRatio || 1, 2.5);
    return this.zoom * dpr;
  }

  private syncRenderFocus(centerPage = this.currentPage): void {
    if (!this.metadata || this.metadata.page_count === 0) return;
    const clamped = Math.max(0, Math.min(centerPage, this.metadata.page_count - 1));
    const scale = this.targetRenderScale();
    const scaleMicros = Math.max(1, Math.round(scale * 1_000_000));
    const key = `${this.metadata.generation}:${clamped}:${scaleMicros}:${this.renderGen}`;
    if (key === this.lastFocusKey) return;
    this.lastFocusKey = key;
    void invoke("set_render_focus", {
      pageIndex: clamped,
      scale,
      renderGen: this.renderGen,
    }).catch(() => {});
  }

  private disposeSlotResources(slot: PageSlotState): void {
    if (slot.pendingImg) {
      slot.pendingImg.src = "";
      slot.pendingImg = null;
    }
    slot.activeRenderPromise = null;
    if (slot.canvas) {
      slot.canvas.src = "";
      slot.canvas.remove();
      slot.canvas = null;
      slot.renderedScale = 0;
    }
    this.clearSlotTiles(slot);
    if (slot.textLayer) {
      slot.textLayer.remove();
      slot.textLayer = null;
      slot.textLoaded = false;
    }
    if (slot.linkLayer) {
      slot.linkLayer.remove();
      slot.linkLayer = null;
    }
    slot.linksData = null;
  }

  private releaseOffscreenResources(slot: PageSlotState): void {
    const dist = Math.abs(slot.index - this.currentPage);
    if (dist > 2) {
      if (slot.pendingImg) {
        slot.pendingImg.src = "";
        slot.pendingImg = null;
      }
      slot.activeRenderPromise = null;
      slot.activeRenderGen = 0;
      if (slot.canvas) {
        slot.canvas.src = "";
        slot.canvas.remove();
        slot.canvas = null;
        slot.renderedScale = 0;
      }
      this.clearSlotTiles(slot);
    }
    if (dist > 3) {
      if (slot.textLayer) {
        slot.textLayer.remove();
        slot.textLayer = null;
        slot.textLoaded = false;
      }
      if (slot.linkLayer) {
        slot.linkLayer.remove();
        slot.linkLayer = null;
      }
    }
  }

  private cacheTextLayout(pageIndex: number, layout: PageTextLayout): void {
    this.textLayoutCache.delete(pageIndex);
    if (this.textLayoutCache.size >= 24) {
      const oldest = this.textLayoutCache.keys().next().value;
      if (oldest !== undefined) {
        this.textLayoutCache.delete(oldest);
      }
    }
    this.textLayoutCache.set(pageIndex, layout);
  }

  private restoreDragSelection(startX: number, startY: number, endX: number, endY: number): void {
    if (Math.abs(endX - startX) < 3 && Math.abs(endY - startY) < 3) return;
    const sel = window.getSelection();
    if (!sel || !sel.isCollapsed) return;

    const docAny = document as unknown as {
      caretRangeFromPoint?: (x: number, y: number) => Range | null;
    };
    if (typeof docAny.caretRangeFromPoint !== "function") return;
    const r1 = docAny.caretRangeFromPoint(startX, startY);
    const r2 = docAny.caretRangeFromPoint(endX, endY);
    if (!r1 || !r2) return;

    const forward =
      r1.compareBoundaryPoints(Range.START_TO_START, r2) <= 0;
    const range = document.createRange();
    if (forward) {
      range.setStart(r1.startContainer, r1.startOffset);
      range.setEnd(r2.startContainer, r2.startOffset);
    } else {
      range.setStart(r2.startContainer, r2.startOffset);
      range.setEnd(r1.startContainer, r1.startOffset);
    }
    sel.removeAllRanges();
    sel.addRange(range);
  }

  private mountTextLayout(slot: PageSlotState, pageIndex: number, layout: PageTextLayout): void {
    if (!slot.textLayer) {
      const layer = document.createElement("div");
      layer.className = "text-layer";
      slot.element.appendChild(layer);
      slot.textLayer = layer;
    }
    this.populateTextLayer(slot, layout);
    slot.textLoaded = true;
    if (this.pendingSelectionDrag?.pageIndex === pageIndex) {
      const drag = this.pendingSelectionDrag;
      this.pendingSelectionDrag = null;
      this.restoreDragSelection(drag.startX, drag.startY, drag.endX, drag.endY);
    }
  }

  private async ensureTextLayer(pageIndex: number, forceReload = false): Promise<void> {
    const slot = this.mountedSlots.get(pageIndex);
    if (!slot || slot.textLoading || (slot.textLoaded && !forceReload)) return;

    const docGen = this.metadata.generation;
    const cached = !forceReload ? this.textLayoutCache.get(pageIndex) : undefined;
    if (cached) {
      this.cacheTextLayout(pageIndex, cached);
      this.mountTextLayout(slot, pageIndex, cached);
      return;
    }

    slot.textLoading = true;
    try {
      const layout = await invoke<PageTextLayout>("get_page_text_layout", { pageIndex });
      if (this.metadata.generation !== docGen) return;
      this.cacheTextLayout(pageIndex, layout);
      this.mountTextLayout(slot, pageIndex, layout);
    } catch {
      // Ignore if page has no extractable text.
    } finally {
      slot.textLoading = false;
    }
  }

  private populateTextLayer(slot: PageSlotState, layout: PageTextLayout): void {
    const layer = slot.textLayer;
    if (!layer) return;
    layer.innerHTML = "";
    layer.style.width = `${layout.width}px`;
    layer.style.height = `${layout.height}px`;
    layer.style.transform = `scale(${this.zoom})`;

    const frag = document.createDocumentFragment();
    for (const sp of layout.spans) {
      const span = document.createElement("span");
      span.className = "text-word";
      span.textContent = sp.text + " ";
      span.dataset.page = String(layout.page);
      span.dataset.lineId = String(sp.line_id);
      span.dataset.x1 = String(sp.x1);
      span.dataset.y1 = String(sp.y1);
      span.dataset.x2 = String(sp.x2);
      span.dataset.y2 = String(sp.y2);

      // Laid out once at 1:1 PDF points; zoom scales the entire layer via GPU transform.
      const h = Math.max(4, sp.y2 - sp.y1);
      const w = Math.max(2, sp.x2 - sp.x1);
      span.style.left = `${sp.x1}px`;
      span.style.top = `${sp.y1}px`;
      span.style.width = `${w}px`;
      span.style.height = `${h}px`;
      span.style.fontSize = `${h * 0.85}px`;

      frag.appendChild(span);
    }
    layer.appendChild(frag);
  }

  private async ensureLinkLayer(pageIndex: number): Promise<void> {
    const slot = this.mountedSlots.get(pageIndex);
    if (!slot || slot.linksLoading) return;
    if (slot.linksData && slot.linksDocGen === this.metadata.generation) {
      if (slot.linkLayer) {
        slot.linkLayer.style.transform = `scale(${this.zoom})`;
      }
      return;
    }

    slot.linksLoading = true;
    try {
      const dto = await invoke<PageLinksDto>("get_page_links", { pageIndex });
      slot.linksData = dto;
      slot.linksDocGen = this.metadata.generation;

      if (!slot.linkLayer) {
        const layer = document.createElement("div");
        layer.className = "link-layer";
        slot.element.appendChild(layer);
        slot.linkLayer = layer;
      }
      this.populateLinkLayer(slot, dto);
    } catch {
      // Ignore if page link extraction fails.
    } finally {
      slot.linksLoading = false;
    }
  }

  private populateLinkLayer(slot: PageSlotState, dto: PageLinksDto): void {
    const layer = slot.linkLayer;
    if (!layer) return;
    layer.innerHTML = "";
    layer.style.width = `${dto.width}px`;
    layer.style.height = `${dto.height}px`;
    layer.style.transform = `scale(${this.zoom})`;

    const frag = document.createDocumentFragment();
    for (const link of dto.links) {
      const el = document.createElement("div");
      el.className = "pdf-link";
      el.style.left = `${link.x1}px`;
      el.style.top = `${link.y1}px`;
      el.style.width = `${Math.max(2, link.x2 - link.x1)}px`;
      el.style.height = `${Math.max(2, link.y2 - link.y1)}px`;

      el.addEventListener("mouseenter", (e) => {
        if (!this.linkHints.isActive()) {
          this.showLinkTooltip(e.clientX, e.clientY);
        }
      });
      el.addEventListener("mousemove", (e) => {
        if (!this.linkHints.isActive()) {
          this.showLinkTooltip(e.clientX, e.clientY);
        }
      });
      el.addEventListener("mouseleave", () => {
        this.hideLinkTooltip();
      });
      el.addEventListener("click", (e) => {
        if (this.linkHints.isActive()) return;
        // Do not open link if the user dragged to select text.
        if (this.pointerDownPos) {
          const dist = Math.hypot(
            e.clientX - this.pointerDownPos.x,
            e.clientY - this.pointerDownPos.y
          );
          if (dist > 4) return;
        }
        e.preventDefault();
        e.stopPropagation();
        this.hideLinkTooltip();
        void this.openPdfLink(link);
      });

      frag.appendChild(el);
    }
    layer.appendChild(frag);
  }

  private showLinkTooltip(clientX: number, clientY: number): void {
    this.linkTooltipEl.textContent = "Open link";
    this.linkTooltipEl.classList.remove("hidden");
    const left = Math.min(clientX + 12, window.innerWidth - 88);
    const top = Math.min(clientY + 18, window.innerHeight - 30);
    this.linkTooltipEl.style.left = `${Math.max(4, left)}px`;
    this.linkTooltipEl.style.top = `${Math.max(4, top)}px`;
  }

  private hideLinkTooltip(): void {
    this.linkTooltipEl.classList.add("hidden");
  }

  private async openPdfLink(link: PdfLink): Promise<void> {
    const target = link.target;
    if (target.kind === "internal") {
      const clampedPage = Math.min(target.page, Math.max(this.metadata.page_count - 1, 0));
      this.scrollToPosition(clampedPage, target.y_ratio, 0);
      return;
    }
    if (target.kind === "named") {
      const name = target.name.toLowerCase();
      if (name === "nextpage") {
        this.scrollToPosition(Math.min(this.currentPage + 1, this.metadata.page_count - 1), 0, 0);
      } else if (name === "prevpage") {
        this.scrollToPosition(Math.max(this.currentPage - 1, 0), 0, 0);
      } else if (name === "firstpage") {
        this.scrollToPosition(0, 0, 0);
      } else if (name === "lastpage") {
        this.scrollToPosition(Math.max(this.metadata.page_count - 1, 0), 0, 0);
      }
      return;
    }
    if (target.kind === "external") {
      try {
        await invoke("open_external_link", { url: target.url });
      } catch (err) {
        this.showToast(`Failed to open link: ${String(err)}`, "error", 4000);
      }
    }
  }

  private async activateLinkHintMode(): Promise<void> {
    this.cancelLinkHintMode();
    this.hideLinkTooltip();

    const vpRect = this.viewport.getBoundingClientRect();
    const visibleSlots = Array.from(this.mountedSlots.values()).filter((s) => s.visible);
    await Promise.all(visibleSlots.map((s) => this.ensureLinkLayer(s.index)));

    const visibleLinks: Array<{
      link: PdfLink;
      clientRect: { left: number; top: number; width: number; height: number };
    }> = [];

    for (const slot of visibleSlots) {
      if (!slot.linksData) continue;
      const slotRect = slot.element.getBoundingClientRect();
      for (const link of slot.linksData.links) {
        const left = slotRect.left + link.x1 * this.zoom;
        const top = slotRect.top + link.y1 * this.zoom;
        const width = (link.x2 - link.x1) * this.zoom;
        const height = (link.y2 - link.y1) * this.zoom;
        const right = left + width;
        const bottom = top + height;

        if (
          right > vpRect.left &&
          left < vpRect.right &&
          bottom > vpRect.top &&
          top < vpRect.bottom
        ) {
          visibleLinks.push({
            link,
            clientRect: { left, top, width, height },
          });
        }
      }
    }

    if (visibleLinks.length === 0) {
      this.showToast("No links visible in viewport", "info", 1600);
      return;
    }

    visibleLinks.sort((a, b) => {
      const rowDiff = Math.round(a.clientRect.top / 4) - Math.round(b.clientRect.top / 4);
      return rowDiff !== 0 ? rowDiff : a.clientRect.left - b.clientRect.left;
    });

    const labels = await invoke<string[]>("generate_link_hints", {
      count: visibleLinks.length,
    });
    this.linkHints.activate(visibleLinks, labels, vpRect);
  }

  private cancelLinkHintMode(): void {
    this.linkHints.clear();
  }

  private setZoom(nextZoom: number, explicitAnchor?: { page: number; y_ratio: number; x_ratio: number }): void {
    if (this.linkHints.isActive()) {
      this.cancelLinkHintMode();
    }
    this.hideLinkTooltip();
    const clamped = Math.min(this.settings.max_zoom, Math.max(this.settings.min_zoom, nextZoom));
    if (Math.abs(clamped - this.zoom) < 0.002) {
      if (explicitAnchor) {
        this.scrollToPosition(explicitAnchor.page, explicitAnchor.y_ratio, explicitAnchor.x_ratio);
      }
      return;
    }

    const anchor = explicitAnchor ?? this.capturePosition();
    this.zoom = clamped;
    this.renderGen += 1;

    this.recomputePageGeometry();

    // Update mounted page slot boxes and scale text layers in one pass (no forced reflow).
    const scaleStr = `scale(${this.zoom})`;
    for (const slot of this.mountedSlots.values()) {
      const sz = this.metadata.page_sizes[slot.index] ?? { width: 612, height: 792 };
      slot.element.style.width = `${Math.round(sz.width * this.zoom)}px`;
      slot.element.style.height = `${this.pageHeights[slot.index]}px`;
      if (slot.textLayer) {
        slot.textLayer.style.transform = scaleStr;
      }
      if (slot.linkLayer) {
        slot.linkLayer.style.transform = scaleStr;
      }
    }
    this.scrollToPosition(anchor.page, anchor.y_ratio, anchor.x_ratio);
    const [visStart, visEnd] = this.findVisibleRange(
      this.viewport.scrollTop - 400,
      this.viewport.scrollTop + this.viewport.clientHeight + 900,
    );
    this.syncMountedWindow(visStart, visEnd);
    this.lastAnchor = anchor;
    this.updateHud();
    this.scheduleZoomRender();
    this.scheduleSaveReadingPosition();
  }

  private applyFitMode(anchor: { page: number; y_ratio: number; x_ratio: number }): void {
    const pageIdx = Math.min(anchor.page, Math.max(this.metadata.page_sizes.length - 1, 0));
    const sz = this.metadata.page_sizes[pageIdx] ?? { width: 612, height: 792 };
    let targetZoom = this.zoom;

    if (this.fitMode === "width") {
      const availW = Math.max(120, this.viewport.clientWidth - CONTAINER_SIDE_PAD * 2);
      targetZoom = availW / Math.max(1, sz.width);
    } else if (this.fitMode === "height") {
      const availH = Math.max(120, this.viewport.clientHeight - CONTAINER_TOP_PAD * 2);
      targetZoom = availH / Math.max(1, sz.height);
    }

    this.setZoom(targetZoom, anchor);
    this.scheduleSaveReadingPosition();
  }

  private async toggleFullscreen(): Promise<void> {
    if (this.linkHints.isActive()) {
      this.cancelLinkHintMode();
    }
    const anchor = this.capturePosition();
    this.lastAnchor = anchor;
    try {
      await invoke<boolean>("toggle_fullscreen");
      this.viewport.focus();
      window.requestAnimationFrame(() => {
        if (this.fitMode !== "none") {
          this.applyFitMode(anchor);
        } else {
          this.scrollToPosition(anchor.page, anchor.y_ratio, anchor.x_ratio);
        }
      });
    } catch (err) {
      this.showToast(`Fullscreen failed: ${String(err)}`, "error", 4000);
    }
  }

  private scheduleZoomRender(): void {
    if (this.zoomRafId !== null) {
      return;
    }
    this.zoomRafId = window.requestAnimationFrame(() => {
      this.zoomRafId = null;
      this.renderVisibleAndAdjacent();
    });
  }

  private toggleSidebar(): void {
    this.toggleSidebarPanel("index");
  }

  private async toggleHighlightsSidebar(): Promise<void> {
    this.toggleSidebarPanel("highlights");
    if (this.highlightsSidebarVisible) {
      await this.refreshHighlights();
    }
  }

  private async toggleBookmarksSidebar(): Promise<void> {
    this.toggleSidebarPanel("bookmarks");
    if (this.bookmarksSidebarVisible) {
      await this.refreshBookmarks();
    }
  }

  private async toggleHistorySidebar(): Promise<void> {
    this.toggleSidebarPanel("history");
    if (this.historySidebarVisible) {
      await this.refreshHistory();
    }
  }

  private toggleSidebarPanel(which: "index" | "highlights" | "bookmarks" | "history"): void {
    if (this.linkHints.isActive()) {
      this.cancelLinkHintMode();
    }
    const anchor = this.capturePosition();

    if (which === "index") {
      this.sidebarVisible = !this.sidebarVisible;
      this.sidebar.classList.toggle("hidden", !this.sidebarVisible);
    } else if (which === "highlights") {
      this.highlightsSidebarVisible = !this.highlightsSidebarVisible;
      this.highlightsSidebar.classList.toggle("hidden", !this.highlightsSidebarVisible);
    } else if (which === "bookmarks") {
      this.bookmarksSidebarVisible = !this.bookmarksSidebarVisible;
      this.bookmarksSidebar.classList.toggle("hidden", !this.bookmarksSidebarVisible);
    } else {
      this.historySidebarVisible = !this.historySidebarVisible;
      this.historySidebar.classList.toggle("hidden", !this.historySidebarVisible);
    }

    if (this.fitMode !== "none") {
      this.applyFitMode(anchor);
    } else {
      this.scrollToPosition(anchor.page, anchor.y_ratio, anchor.x_ratio);
      this.lastAnchor = anchor;
    }
  }

  private async refreshHighlights(): Promise<void> {
    try {
      this.highlights = await invoke<HighlightDto[]>("list_highlights");
      this.renderHighlightsSidebar();
    } catch {
      // Ignore transient errors.
    }
  }

  private async refreshBookmarks(): Promise<void> {
    try {
      this.bookmarks = await invoke<BookmarkEntryDto[]>("list_bookmarks");
      this.renderBookmarksSidebar();
    } catch {
      // Ignore transient errors.
    }
  }

  private async refreshHistory(): Promise<void> {
    try {
      this.history = await invoke<HistoryEntryDto[]>("list_history");
      this.renderHistorySidebar();
    } catch {
      // Ignore transient errors.
    }
  }

  private renderHistorySidebar(): void {
    this.historyCountEl.textContent = String(this.history.length);
    this.historyListEl.innerHTML = "";

    if (this.history.length === 0) {
      const empty = document.createElement("div");
      empty.className = "outline-empty";
      empty.textContent = "No document history yet.";
      this.historyListEl.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    for (const entry of this.history) {
      const row = document.createElement("div");
      const isCurrent = entry.canonical_path === this.metadata.file_path;
      row.className = isCurrent ? "panel-item active-doc" : "panel-item";

      const main = document.createElement("div");
      main.className = "panel-item-main";

      const nameEl = document.createElement("div");
      nameEl.className = "outline-label";
      nameEl.textContent = entry.title ? `${entry.file_name} — ${entry.title}` : entry.file_name;
      nameEl.title = entry.canonical_path;

      const pathEl = document.createElement("div");
      pathEl.className = "history-path";
      pathEl.textContent = entry.canonical_path;
      pathEl.title = entry.canonical_path;

      main.appendChild(nameEl);
      main.appendChild(pathEl);
      row.appendChild(main);

      row.addEventListener("click", () => {
        if (!isCurrent) {
          void this.requestSwitchDocument(entry.canonical_path);
        }
        this.viewport.focus();
      });

      frag.appendChild(row);
    }
    this.historyListEl.appendChild(frag);
  }

  private async requestSwitchDocument(targetPath: string): Promise<void> {
    if (this.metadata.has_unsaved_changes) {
      this.pendingSwitchPath = targetPath;
      this.openCloseModal(
        "Unsaved Changes",
        "You have unsaved highlights in this PDF. Save before switching documents?"
      );
      return;
    }
    await this.performSwitchDocument(targetPath);
  }

  private async performSwitchDocument(targetPath: string): Promise<void> {
    try {
      if (this.linkHints.isActive()) {
        this.cancelLinkHintMode();
      }
      this.hideLinkTooltip();
      if (this.positionSaveTimer !== null) {
        window.clearTimeout(this.positionSaveTimer);
        this.positionSaveTimer = null;
      }
      const leavingPosition = this.initialized ? this.currentReadingPosition() : null;
      const switched = await invoke<SwitchDocumentPayload>("switch_document", {
        path: targetPath,
        leavingPosition,
      });
      const wasInitialized = this.initialized;
      this.initialized = false;

      this.metadata = switched.metadata;
      this.outline = switched.outline;
      this.bookmarks = switched.bookmarks ?? [];
      this.highlights = switched.highlights ?? [];
      this.history = switched.history ?? [];
      this.textLayoutCache.clear();
      this.pendingSelectionDrag = null;
      this.hasExplicitPage = false;
      this.userNavigated = false;
      this.renderGen += 1;

      const savedPos = switched.initial_position;
      if (savedPos) {
        this.fitMode = savedPos.fit_mode ?? "none";
        if (this.fitMode === "none" && Number.isFinite(savedPos.zoom)) {
          this.zoom = Math.min(
            this.settings.max_zoom,
            Math.max(this.settings.min_zoom, savedPos.zoom),
          );
        }
      } else {
        this.fitMode = "none";
        this.zoom = this.settings.default_zoom;
      }

      this.buildPageSlots();
      this.renderOutline();
      this.renderHighlightsSidebar();
      this.renderBookmarksSidebar();
      this.renderHistorySidebar();

      if (savedPos) {
        const clamped = this.clampSavedPosition(savedPos);
        if (this.fitMode !== "none") {
          this.applyFitMode(clamped);
        } else {
          this.scrollToPosition(clamped.page, clamped.y_ratio, clamped.x_ratio);
        }
        this.lastAnchor = clamped;
      } else {
        const startPos = { page: 0, y_ratio: 0, x_ratio: 0 };
        this.scrollToPosition(0, 0, 0);
        this.lastAnchor = startPos;
      }
      this.initialized = wasInitialized;
      this.updateHud();
      this.renderVisibleAndAdjacent();
      this.showToast(`Opened ${this.metadata.file_name}`, "info", 1800);
    } catch (err) {
      this.showToast(`Failed to open document: ${String(err)}`, "error", 5000);
    }
  }

  private renderHighlightsSidebar(): void {
    this.highlightsCountEl.textContent = String(this.highlights.length);
    this.highlightsListEl.innerHTML = "";

    if (this.highlights.length === 0) {
      const empty = document.createElement("div");
      empty.className = "outline-empty";
      empty.textContent = "No highlights yet. Select text and press h + colour.";
      this.highlightsListEl.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    for (const hl of this.highlights) {
      const row = document.createElement("div");
      row.className = "panel-item";

      const main = document.createElement("div");
      main.className = "panel-item-main";

      const meta = document.createElement("div");
      meta.className = "panel-item-meta";

      const swatch = document.createElement("span");
      swatch.className = "highlight-swatch";
      swatch.style.backgroundColor = hl.color_hex;
      swatch.title = hl.color_name;

      const colorLabel = document.createElement("span");
      colorLabel.textContent = hl.color_name;

      const pageLabel = document.createElement("span");
      pageLabel.textContent = `· p. ${hl.page + 1}`;

      meta.appendChild(swatch);
      meta.appendChild(colorLabel);
      meta.appendChild(pageLabel);

      const snippet = document.createElement("div");
      snippet.className = "highlight-snippet";
      snippet.textContent = hl.text || "(Highlighted region)";
      snippet.title = hl.text || "";

      main.appendChild(meta);
      main.appendChild(snippet);

      const delBtn = document.createElement("button");
      delBtn.className = "panel-delete-btn";
      delBtn.type = "button";
      delBtn.title = "Delete highlight";
      delBtn.setAttribute("aria-label", "Delete highlight");
      delBtn.textContent = "×";
      delBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        void this.deleteHighlight(hl.page, hl.highlight_index);
      });

      row.appendChild(main);
      row.appendChild(delBtn);
      row.addEventListener("click", () => {
        this.scrollToPosition(hl.page, hl.y_ratio, 0);
        this.viewport.focus();
      });

      frag.appendChild(row);
    }
    this.highlightsListEl.appendChild(frag);
  }

  private renderBookmarksSidebar(): void {
    this.bookmarksCountEl.textContent = String(this.bookmarks.length);
    this.bookmarksListEl.innerHTML = "";

    if (this.bookmarks.length === 0) {
      const empty = document.createElement("div");
      empty.className = "outline-empty";
      empty.textContent = "No bookmarks yet. Press m + <letter> to set one.";
      this.bookmarksListEl.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    for (const bm of this.bookmarks) {
      const row = document.createElement("div");
      row.className = "panel-item";

      const main = document.createElement("div");
      main.className = "panel-item-main";

      const meta = document.createElement("div");
      meta.className = "panel-item-meta";

      const badge = document.createElement("span");
      badge.className = "bookmark-letter";
      badge.textContent = bm.letter;

      const pageSpan = document.createElement("span");
      pageSpan.textContent = `p. ${bm.page + 1}`;

      const posSpan = document.createElement("span");
      posSpan.textContent = `· ${Math.round(bm.y_ratio * 100)}%`;

      const zoomSpan = document.createElement("span");
      zoomSpan.textContent = `· ${Math.round(bm.zoom * 100)}%`;

      meta.appendChild(badge);
      meta.appendChild(pageSpan);
      meta.appendChild(posSpan);
      meta.appendChild(zoomSpan);

      main.appendChild(meta);

      const delBtn = document.createElement("button");
      delBtn.className = "panel-delete-btn";
      delBtn.type = "button";
      delBtn.title = `Delete bookmark '${bm.letter}'`;
      delBtn.setAttribute("aria-label", `Delete bookmark ${bm.letter}`);
      delBtn.textContent = "×";
      delBtn.addEventListener("click", (e) => {
        e.stopPropagation();
        void this.deleteBookmark(bm.letter);
      });

      row.appendChild(main);
      row.appendChild(delBtn);
      row.addEventListener("click", () => {
        const clampedPage = Math.min(bm.page, Math.max(this.metadata.page_count - 1, 0));
        this.scrollToPosition(clampedPage, bm.y_ratio, bm.x_ratio);
        this.viewport.focus();
      });

      frag.appendChild(row);
    }
    this.bookmarksListEl.appendChild(frag);
  }

  private applyPageSizesUpdate(payload: PageSizesUpdatePayload): void {
    if (
      payload.generation !== this.metadata.generation ||
      payload.page_sizes.length !== this.metadata.page_count
    ) {
      return;
    }

    const pos = this.initialized ? this.capturePosition() : this.lastAnchor;
    const prevSizes = this.metadata.page_sizes;
    this.metadata.page_sizes = payload.page_sizes;
    this.metadata.sizes_exact = true;
    this.recomputePageGeometry();

    for (const slot of this.mountedSlots.values()) {
      const prev = prevSizes[slot.index];
      const next = this.metadata.page_sizes[slot.index] ?? { width: 612, height: 792 };
      slot.element.style.width = `${Math.round(next.width * this.zoom)}px`;
      slot.element.style.height = `${this.pageHeights[slot.index]}px`;

      if (
        prev &&
        (Math.abs(prev.width - next.width) > 0.25 ||
          Math.abs(prev.height - next.height) > 0.25)
      ) {
        slot.renderedDocGen = 0;
        slot.linksData = null;
        if (slot.textLayer) {
          slot.textLayer.remove();
          slot.textLayer = null;
          slot.textLoaded = false;
        }
        if (slot.linkLayer) {
          slot.linkLayer.remove();
          slot.linkLayer = null;
        }
      }
    }

    if (this.fitMode !== "none") {
      this.applyFitMode(pos);
    } else {
      this.scrollToPosition(pos.page, pos.y_ratio, pos.x_ratio);
    }
    this.lastAnchor = { ...pos };
    if (this.initialized) {
      this.renderVisibleAndAdjacent();
    }
  }

  private async deleteHighlight(pageIndex: number, highlightIndex: number): Promise<void> {
    try {
      this.highlights = await invoke<HighlightDto[]>("remove_highlight", {
        pageIndex,
        highlightIndex,
      });
      this.renderHighlightsSidebar();
      const slot = this.mountedSlots.get(pageIndex);
      if (slot) {
        await this.ensurePageRendered(slot, true, 0);
      }
      this.metadata.has_unsaved_changes = true;
      this.updateHud();
      this.showToast("Highlight deleted — Ctrl+s to save", "info", 2000);
    } catch (err) {
      this.showToast(`Failed to delete highlight: ${String(err)}`, "error", 4000);
    }
  }

  private async deleteBookmark(letter: string): Promise<void> {
    try {
      this.bookmarks = await invoke<BookmarkEntryDto[]>("delete_bookmark", { letter });
      this.renderBookmarksSidebar();
      this.showToast(`Bookmark '${letter}' deleted`, "info", 1600);
    } catch (err) {
      this.showToast(`Failed to delete bookmark '${letter}': ${String(err)}`, "error", 4000);
    }
  }

  private renderOutline(): void {
    this.outlineTree.innerHTML = "";
    this.sidebarBadge.textContent =
      this.outline.source === "pdf_outline" ? "PDF Outline" : "Auto Headings";

    if (this.outline.items.length === 0) {
      const empty = document.createElement("div");
      empty.className = "outline-empty";
      empty.textContent = "No outline or headings detected.";
      this.outlineTree.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    const renderNodes = (nodes: OutlineNode[], depth: number) => {
      for (const node of nodes) {
        const row = document.createElement("div");
        row.className = "outline-item";
        row.style.paddingLeft = `${12 + Math.min(depth, 4) * 14}px`;

        const label = document.createElement("span");
        label.className = "outline-label";
        label.textContent = node.title;
        label.title = node.title;

        const pg = document.createElement("span");
        pg.className = "outline-page";
        pg.textContent = String(node.page + 1);

        row.appendChild(label);
        row.appendChild(pg);
        row.dataset.page = String(node.page);
        row.dataset.yRatio = String(node.y_ratio);
        frag.appendChild(row);

        if (node.children.length > 0) {
          renderNodes(node.children, depth + 1);
        }
      }
    };
    renderNodes(this.outline.items, 0);
    this.outlineTree.appendChild(frag);
  }

  private async highlightCurrentSelection(color: HighlightColor): Promise<void> {
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
      this.showToast("Select text first, then press h + colour", "info", 2200);
      return;
    }

    const selectedText = sel.toString().trim();
    const range = sel.getRangeAt(0);
    const byPage = new Map<number, Map<number, TopDownRect>>();

    for (const slot of this.mountedSlots.values()) {
      if (!slot.textLayer || !range.intersectsNode(slot.textLayer)) continue;
      const spans = slot.textLayer.querySelectorAll<HTMLElement>(".text-word");
      spans.forEach((span) => {
        if (!range.intersectsNode(span)) return;
        const lineId = Number(span.dataset.lineId ?? "0");
        const rect: TopDownRect = {
          x1: Number(span.dataset.x1),
          y1: Number(span.dataset.y1),
          x2: Number(span.dataset.x2),
          y2: Number(span.dataset.y2),
        };
        let pageLines = byPage.get(slot.index);
        if (!pageLines) {
          pageLines = new Map<number, TopDownRect>();
          byPage.set(slot.index, pageLines);
        }
        const prev = pageLines.get(lineId);
        if (prev) {
          prev.x1 = Math.min(prev.x1, rect.x1);
          prev.y1 = Math.min(prev.y1, rect.y1);
          prev.x2 = Math.max(prev.x2, rect.x2);
          prev.y2 = Math.max(prev.y2, rect.y2);
        } else {
          pageLines.set(lineId, rect);
        }
      });
    }

    if (byPage.size === 0) {
      this.showToast("No selectable PDF text in current selection", "warn", 2400);
      return;
    }

    for (const [pageIndex, linesMap] of byPage.entries()) {
      const rects = Array.from(linesMap.values());
      this.highlights = await invoke<HighlightDto[]>("add_highlight", {
        pageIndex,
        rects,
        selectedText,
        color,
      });
      const slot = this.mountedSlots.get(pageIndex);
      if (slot) {
        await this.ensurePageRendered(slot, true, 0);
      }
    }

    sel.removeAllRanges();
    this.metadata.has_unsaved_changes = true;
    this.updateHud();
    this.renderHighlightsSidebar();
    this.showToast(`Highlighted (${color}) — Ctrl+s to save`, "info", 2000);
  }

  private async saveDocument(): Promise<void> {
    try {
      const updated = await invoke<DocumentMetadata>("save_document");
      this.metadata.content_hash = updated.content_hash;
      this.metadata.has_unsaved_changes = updated.has_unsaved_changes;
      this.updateHud();
      this.showToast("Saved highlights to PDF", "info", 2000);
    } catch (err) {
      this.showToast(`Save failed: ${String(err)}`, "error", 5000);
    }
  }

  private async setBookmark(letter: string): Promise<void> {
    const pos = this.capturePosition();
    try {
      await invoke("set_bookmark", {
        letter,
        page: pos.page,
        yRatio: pos.y_ratio,
        xRatio: pos.x_ratio,
        zoom: this.zoom,
      });
      await this.refreshBookmarks();
      this.showToast(`Bookmark '${letter}' set (p. ${pos.page + 1})`, "info", 1800);
    } catch (err) {
      this.showToast(`Failed to set bookmark '${letter}': ${String(err)}`, "error", 4000);
    }
  }

  private async jumpBookmark(letter: string): Promise<void> {
    try {
      const pos = await invoke<BookmarkPosition | null>("jump_bookmark", { letter });
      if (!pos) {
        this.showToast(`Bookmark '${letter}' is not set`, "info", 1800);
        return;
      }
      const clampedPage = Math.min(pos.page, Math.max(this.metadata.page_count - 1, 0));
      this.scrollToPosition(clampedPage, pos.y_ratio, pos.x_ratio);
      this.showToast(`Jumped to bookmark '${letter}' (p. ${clampedPage + 1})`, "info", 1500);
    } catch (err) {
      this.showToast(`Failed to jump to bookmark '${letter}': ${String(err)}`, "error", 4000);
    }
  }

  private handlePdfReloaded(outcome: ReloadOutcome): void {
    if (this.linkHints.isActive()) {
      this.cancelLinkHintMode();
    }
    this.hideLinkTooltip();
    this.textLayoutCache.clear();
    this.pendingSelectionDrag = null;
    const pos = this.capturePosition();
    this.metadata = outcome.metadata;
    this.outline = outcome.outline;

    if (this.mountedSlots.size > 0 && this.pageOffsets.length === this.metadata.page_count) {
      this.reusePageSlotsOnReload();
    } else {
      this.buildPageSlots();
    }
    this.renderOutline();

    const clampedPage = Math.min(pos.page, Math.max(this.metadata.page_count - 1, 0));
    const clampedPos = { page: clampedPage, y_ratio: pos.y_ratio, x_ratio: pos.x_ratio };
    if (this.fitMode !== "none") {
      this.applyFitMode(clampedPos);
    } else {
      this.scrollToPosition(clampedPos.page, clampedPos.y_ratio, clampedPos.x_ratio);
    }
    this.updateHud();
    this.renderVisibleAndAdjacent();
    void this.refreshHighlights();
    void this.refreshBookmarks();
    this.showToast("PDF reloaded", "info", 1600);
  }

  private reusePageSlotsOnReload(): void {
    this.recomputePageGeometry();
    for (const slot of this.mountedSlots.values()) {
      const sz = this.metadata.page_sizes[slot.index] ?? { width: 612, height: 792 };
      slot.element.style.width = `${Math.round(sz.width * this.zoom)}px`;
      slot.element.style.height = `${this.pageHeights[slot.index]}px`;
      slot.renderedDocGen = 0;
      slot.activeRenderGen = 0;
      slot.linksDocGen = 0;
      slot.linksData = null;
      this.clearSlotTiles(slot);
      if (slot.textLayer) {
        slot.textLayer.remove();
        slot.textLayer = null;
        slot.textLoaded = false;
      }
      if (slot.linkLayer) {
        slot.linkLayer.remove();
        slot.linkLayer = null;
      }
      if (!slot.visible) {
        if (slot.pendingImg) {
          slot.pendingImg.src = "";
          slot.pendingImg = null;
        }
        slot.activeRenderPromise = null;
        if (slot.canvas) {
          slot.canvas.src = "";
          slot.canvas.remove();
          slot.canvas = null;
          slot.renderedScale = 0;
        }
      }
    }
  }

  private clampSavedPosition(pos: ReadingPositionDto): { page: number; y_ratio: number; x_ratio: number } {
    const maxPage = Math.max(0, this.metadata.page_count - 1);
    return {
      page: Math.min(Math.max(0, pos.page), maxPage),
      y_ratio: Math.min(1, Math.max(0, pos.y_ratio)),
      x_ratio: Math.min(1, Math.max(0, pos.x_ratio)),
    };
  }

  private currentReadingPosition(): ReadingPositionDto {
    const pos = this.capturePosition();
    return {
      page: pos.page,
      y_ratio: pos.y_ratio,
      x_ratio: pos.x_ratio,
      zoom: this.zoom,
      fit_mode: this.fitMode,
    };
  }

  private scheduleSaveReadingPosition(): void {
    if (!this.initialized) return;
    if (this.positionSaveTimer !== null) {
      window.clearTimeout(this.positionSaveTimer);
    }
    this.positionSaveTimer = window.setTimeout(() => {
      this.positionSaveTimer = null;
      void this.flushReadingPosition();
    }, 250);
  }

  private async flushReadingPosition(): Promise<void> {
    if (!this.initialized || this.metadata.page_count === 0) return;
    if (this.positionSaveTimer !== null) {
      window.clearTimeout(this.positionSaveTimer);
      this.positionSaveTimer = null;
    }
    try {
      await invoke("save_reading_position", {
        position: this.currentReadingPosition(),
      });
    } catch {
      // Best-effort background persistence; avoid surfacing errors during unload/scroll.
    }
  }

  private capturePosition(): { page: number; y_ratio: number; x_ratio: number } {
    this.updateCurrentPageFromScroll();
    const slotTop = this.pageOffsets[this.currentPage] ?? 0;
    const slotH = Math.max(1, this.pageHeights[this.currentPage] ?? 1);
    const yRatio = Math.min(1, Math.max(0, (this.viewport.scrollTop - slotTop) / slotH));
    const maxScrollX = Math.max(1, this.viewport.scrollWidth - this.viewport.clientWidth);
    const xRatio = Math.min(1, Math.max(0, this.viewport.scrollLeft / maxScrollX));
    return { page: this.currentPage, y_ratio: yRatio, x_ratio: xRatio };
  }

  private scrollToPosition(page: number, yRatio: number, xRatio: number): void {
    if (page < 0 || page >= this.pageOffsets.length) return;
    const slotTop = this.pageOffsets[page];
    const slotH = this.pageHeights[page];
    const targetTop = slotTop + slotH * Math.min(1, Math.max(0, yRatio));
    this.viewport.scrollTop = Math.max(0, targetTop);
    const maxScrollX = Math.max(0, this.viewport.scrollWidth - this.viewport.clientWidth);
    if (maxScrollX > 0) {
      this.viewport.scrollLeft = maxScrollX * Math.min(1, Math.max(0, xRatio));
    }
    const pageChanged = this.currentPage !== page;
    this.currentPage = page;
    this.updateHud();
    if (this.initialized) {
      this.syncRenderFocus(page);
      if (pageChanged) {
        this.renderVisibleAndAdjacent();
      }
    }
  }

  private updateCurrentPageFromScroll(): void {
    if (this.pageOffsets.length === 0) return;
    const viewMid = this.viewport.scrollTop + this.viewport.clientHeight * 0.35;

    let lo = 0;
    let hi = this.pageOffsets.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (this.pageOffsets[mid] <= viewMid) {
        lo = mid;
      } else {
        hi = mid - 1;
      }
    }

    if (this.currentPage !== lo) {
      this.currentPage = lo;
      this.updateHud();
      if (this.initialized) {
        this.syncRenderFocus(lo);
        for (const slot of this.mountedSlots.values()) {
          if (Math.abs(slot.index - lo) > 2 && slot.pendingImg) {
            slot.pendingImg.src = "";
            slot.pendingImg = null;
            slot.activeRenderPromise = null;
            slot.activeRenderGen = 0;
          }
        }
      }
    }
  }

  private updateHud(): void {
    this.hudPage.textContent = `${this.currentPage + 1} / ${Math.max(1, this.metadata.page_count)}`;
    this.hudZoom.textContent = `${Math.round(this.zoom * 100)}%`;
    this.hudDirty.classList.toggle("hidden", !this.metadata.has_unsaved_changes);
  }

  private openCloseModal(
    title = "Unsaved Changes",
    body = "You have unsaved highlights in this PDF. Save before closing?"
  ): void {
    const titleEl = document.getElementById("close-modal-title");
    const bodyEl = this.closeModal.querySelector("p");
    if (titleEl) titleEl.textContent = title;
    if (bodyEl) bodyEl.textContent = body;
    this.closePromptOpen = true;
    this.closeModal.classList.remove("hidden");
  }

  private async handleCloseModalAction(action: string): Promise<void> {
    this.closePromptOpen = false;
    this.closeModal.classList.add("hidden");
    const switchTarget = this.pendingSwitchPath;
    this.pendingSwitchPath = null;

    if (switchTarget) {
      if (action === "save") {
        await this.saveDocument();
        await this.performSwitchDocument(switchTarget);
      } else if (action === "discard") {
        await this.performSwitchDocument(switchTarget);
      }
      this.viewport.focus();
      return;
    }

    try {
      if (this.positionSaveTimer !== null) {
        window.clearTimeout(this.positionSaveTimer);
        this.positionSaveTimer = null;
      }
      await invoke("confirm_close_action", {
        action,
        leavingPosition: this.initialized ? this.currentReadingPosition() : null,
      });
    } catch (err) {
      this.showToast(`Close action failed: ${String(err)}`, "error", 5000);
    }
    this.viewport.focus();
  }

  private showToast(msg: string, level: "info" | "warn" | "error", durationMs: number): void {
    this.toastEl.textContent = msg;
    this.toastEl.className = `toast ${level === "info" ? "" : level}`;
    if (this.toastTimer !== null) {
      window.clearTimeout(this.toastTimer);
    }
    this.toastTimer = window.setTimeout(() => {
      this.toastEl.classList.add("hidden");
    }, durationMs);
  }
}

window.addEventListener("error", (ev) => {
  void invoke("report_frontend_error", { message: ev.message || String(ev.error) }).catch(() => {});
});

window.addEventListener("unhandledrejection", (ev) => {
  void invoke("report_frontend_error", { message: String(ev.reason) }).catch(() => {});
});

const startViewer = () => {
  const viewer = new MobiViewer();
  viewer.init().catch((err) => {
    void invoke("report_frontend_error", { message: `init failed: ${String(err)}` }).catch(() => {});
  });
};

if (document.readyState === "loading") {
  window.addEventListener("DOMContentLoaded", startViewer);
} else {
  startViewer();
}
