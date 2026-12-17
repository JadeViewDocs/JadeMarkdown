import { pasteboard } from '@kit.BasicServicesKit';
import { common } from '@kit.AbilityKit';
import { util } from '@kit.ArkTS';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { KeyCode } from '@kit.InputKit';
import bridge from 'libjademarkdown.so';
import { ReaderSurface } from './ReaderSurface';
import { VirtualReaderAccessibility, VirtualReaderElement, VirtualReaderNode } from './VirtualReaderAccessibility';
import { ReaderFindBar } from './ReaderFindBar';
import { COPY_HEIGHT, COPY_WIDTH, copyLeft, copyTop, SelectionFrame, SelectionGrip, SelectionRange } from './SelectionChrome';

function rawProbe(): boolean { return AppStorage.get<boolean>('jadeClipboardProbe') === true; }

let nextFocusId: number = 0;

// Public input to the renderer. Do not move document bytes through reactive
// ArkUI state. The controller keeps at most the newest source until mount.
export class JadeMarkdownFindResult {
  position: number = 0;
  total: number = 0;
  truncated: boolean = false;
  seeking: boolean = false;
}

export class JadeMarkdownController {
  private findRevision: number = 0;
  private native?: object;
  private pending?: Uint8Array;
  private findUi?: (open?: boolean) => void;
  private bundled: boolean = false;

  open(bytes: Uint8Array, bundled: boolean): void {
    this.closeFind();
    this.bundled = bundled;
    this.findRevision = (this.findRevision + 1) >>> 0;
    if (this.native) { bridge.document(this.native, bytes, bundled); }
    else { this.pending = bytes; }
  }

  /** Show, hide, or toggle the reusable reader's default search bar. */
  openFind(): void { this.findUi?.(true); }
  closeFind(): void { this.findUi?.(false); }
  toggleFind(): void { this.findUi?.(); }

  /** Find rendered body text and highlight the first result. Empty clears it. */
  find(query: string): void {
    this.findRevision = (this.findRevision + 1) >>> 0;
    if (this.native) { bridge.find(this.native, this.findRevision, query); }
  }

  /** Move among this query's results; wraps at either end. */
  stepFind(previous: boolean = false): void {
    if (this.native) { bridge.findStep(this.native, this.findRevision, previous ? -1 : 1); }
  }

  acceptFind(raw: string): JadeMarkdownFindResult | undefined {
    const fields = raw.split(',');
    if (fields.length !== 5 || Number(fields[0]) !== this.findRevision) { return undefined; }
    const result = new JadeMarkdownFindResult();
    result.position = Number(fields[1]);
    result.total = Number(fields[2]);
    result.truncated = fields[3] === '1';
    result.seeking = fields[4] === '1';
    return result;
  }

  get isBundled(): boolean { return this.bundled; }

  bind(native: object, findUi?: (open?: boolean) => void): void {
    this.native = native;
    this.findUi = findUi;
    const pending = this.pending;
    this.pending = undefined;
    if (pending) { bridge.document(native, pending, this.bundled); }
  }

  unbind(): void { this.native = undefined; this.findUi = undefined; }
}

@Component
export struct JadeMarkdownReader {
  controller: JadeMarkdownController = new JadeMarkdownController();
  @Prop @Watch('onTheme') dark: boolean = false;
  /** Unsigned 0xAARRGGBB, or -1 to use the matching Theme color. */
  @Prop @Watch('onSearchColors') searchHighlight: number = -1;
  @Prop @Watch('onSearchColors') activeSearchHighlight: number = -1;
  @Prop @Watch('onVisibility') active: boolean = false;
  @StorageLink('jadeMarkdownMetrics') @Watch('onMetrics') metricsEpoch: number = 0;
  @State private selection: SelectionFrame = new SelectionFrame();
  @State private virtualNodes: VirtualReaderNode[] = [];
  @State private gripGrabbed: boolean = false;
  @State private findOpen: boolean = false;
  @State private findQuery: string = '';
  @State private findWaiting: boolean = false;
  @State private findResult: JadeMarkdownFindResult = new JadeMarkdownFindResult();

  onReady: () => void = () => {};
  onError: (message: string) => void = () => {};
  onViewport: (width: number) => void = () => {};
  onLinkClick: (url: string) => void = () => {};
  onImageClick: (source: string) => void = () => {};
  onFindResult: (result: JadeMarkdownFindResult) => void = () => {};
  onFindVisibilityChange: (open: boolean) => void = () => {};
  onSelectionChange: (range: SelectionRange | undefined) => void = () => {};
  private lastSelection: string = "";

  private readonly rendererSurface: ReaderSurface = new ReaderSurface();
  private readonly virtualAccessibility: VirtualReaderAccessibility = new VirtualReaderAccessibility();
  private readonly documentFocus: string = 'jade-document-' + String(nextFocusId++);
  private readonly findFocus: string = 'jade-find-query-' + this.documentFocus;
  private mouseDown: boolean = false;
  private mouseLeftSurface: boolean = false;
  private mousePressX: number = 0;
  private mousePressY: number = 0;
  private mousePressTime: number = -1;
  private mouseMoved: boolean = false;
  private lastClickX: number = 0;
  private lastClickY: number = 0;
  private lastClickTime: number = -1;
  private session?: object;
  private areaW: number = 0;
  private areaH: number = 0;
  private lastPanX: number = 0;
  private lastPanY: number = 0;

  aboutToAppear(): void {
    const session: object = bridge.create((kind: number, text: string) => { this.readerEvent(kind, text); });
    this.session = session;
    this.rendererSurface.bind(session, this.getUIContext());
    this.virtualAccessibility.bind(session, (nodes: VirtualReaderNode[]): void => { this.virtualNodes = nodes; });
    this.controller.bind(session, (open?: boolean): void => { this.setFindOpen(open ?? !this.findOpen); });
    this.onTheme();
    this.onSearchColors();
    this.onVisibility();
  }

  aboutToDisappear(): void {
    this.controller.unbind();
    this.virtualAccessibility.unbind();
    this.rendererSurface.unbind();
    if (this.session) { bridge.close(this.session); }
    this.session = undefined;
  }

  private onMetrics(): void { this.rendererSurface.metrics(); }

  private onTheme(): void {
    if (this.session) { bridge.theme(this.session, this.dark); }
  }

  private onSearchColors(): void {
    if (this.session) { bridge.searchColors(this.session, this.searchHighlight, this.activeSearchHighlight); }
  }

  private onVisibility(): void {
    if (this.session) { bridge.visible(this.session, this.active); }
    this.virtualAccessibility.setVisible(this.active);
    if (this.active) { this.rendererSurface.metrics(); }
    else { this.cancelMouse(); }
  }

  private toast(message: string): void {
    try { this.getUIContext().getPromptAction().showToast({ message: message, duration: 1600 }); }
    catch (_error) { if (this.session) { this.onError(message); } }
  }

  private async verifyOwnFixtureCopy(kind: number, written: string, board: pasteboard.SystemPasteboard): Promise<void> {
    // Opt-in test for the built-in example, immediately after a successful write.
    // No clipboard read at launch, before writing, or for user documents.
    if (!this.controller.isBundled || AppStorage.get<boolean>('jadeClipboardProbe') !== true) { return; }
    try {
      const result = await board.getData();
      const observed = result.getPrimaryText();
      let exact = observed === written;
      if (kind === 8) {
        const source = util.TextDecoder.create('utf-8').decodeWithStream(
          await (this.getUIContext().getHostContext() as common.UIAbilityContext).resourceManager.getRawFileContent('preview.md'));
        const fixture = source.match(/^```rust\r?\n([\s\S]*?)^```(?:\r?\n|$)/m)?.[1].replace(/\r\n/g, '\n');
        exact = exact && fixture !== undefined && observed === fixture;
      }
      // Never print clipboard content, including on failure.
      hilog.info(0xD000, 'JadeFixtureProbe', 'kind=%{public}d match=%{public}s expectedUnits=%{public}d readUnits=%{public}d records=%{public}d',
        kind, String(exact), written.length, observed.length, result.getRecordCount());
    } catch (_error) {
      hilog.warn(0xD000, 'JadeFixtureProbe', 'Clipboard round-trip read failed.');
    }
  }

  private async readerEvent(kind: number, text: string): Promise<void> {
    if (!this.session) { return; }
    if (kind === 1 || kind === 8) {
      try {
        const board = pasteboard.getSystemPasteboard();
        await board.setData(pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, text));
        this.toast('已复制');
        await this.verifyOwnFixtureCopy(kind, text, board);
      } catch (_error) {
        this.toast('复制失败');
      }
      return;
    }
    if (kind === 5) {
      const next = text.length === 0 ? new SelectionFrame() : this.rendererSurface.selectionFrame(text);
      if (next) {
        this.selection = next;
        if (!next.start && !next.end) { this.gripGrabbed = false; }
        if (rawProbe() && this.controller.isBundled && next.range) {
          hilog.info(0xD000, 'JadeSelectionProbe', 'frame=%{public}s', text);
        }
        const key = next.range?.key() ?? '';
        if (key !== this.lastSelection) {
          this.lastSelection = key;
          this.onSelectionChange(next.range);
        }
      }
      return;
    }
    if (kind === 9) {
      const result = this.controller.acceptFind(text);
      if (result) {
        if (this.findOpen) { this.findWaiting = false; this.findResult = result; }
        this.onFindResult(result);
      }
      return;
    }
    if (kind === 10) {
      this.virtualAccessibility.accept(text, this.rendererSurface.pixels(1));
      return;
    }
    if (kind === 6) { this.onImageClick(text); }
    else if (kind === 2) { this.onLinkClick(text); }
    else if (kind === 3) { this.onError(text); }
    else if (kind === 4) { this.onReady(); }
    else if (kind === 7) { this.toast(text); }
  }

  private focus(id: string): void {
    try { this.getUIContext().getFocusController().requestFocus(id); }
    catch (_error) { /* A surface may disappear while the page is closing. */ }
  }

  private setFindOpen(open: boolean): void {
    if (!this.session || (!open && !this.findOpen)) { return; }
    if (open !== this.findOpen) {
      this.findOpen = open;
      this.onFindVisibilityChange(open);
      if (!open) {
        this.findQuery = '';
        this.findWaiting = false;
        this.findResult = new JadeMarkdownFindResult();
        this.controller.find('');
      }
    }
    // Wait for the conditional input node to be mounted before requesting focus.
    setTimeout(() => {
      if (this.session && this.active && this.findOpen === open) {
        this.focus(open ? this.findFocus : this.documentFocus);
      }
    }, 0);
  }

  private findText(text: string): void {
    if (text === this.findQuery) { return; }
    this.findQuery = text;
    this.findWaiting = text.length > 0;
    this.findResult = new JadeMarkdownFindResult();
    this.controller.find(text);
  }

  private findCaption(): string {
    if (this.findWaiting) { return '查找中'; }
    if (this.findQuery.length === 0) { return ''; }
    if (this.findResult.total === 0) { return '无结果'; }
    if (this.findResult.seeking) { return '定位中'; }
    return this.findResult.position.toString() + '/' + this.findResult.total.toString() +
      (this.findResult.truncated ? '+' : '');
  }

  private closeFindAndSelection(): void {
    this.pointer(13);
    this.setFindOpen(false);
  }

  private documentKey(event: KeyEvent): void {
    if (!this.active || event.type !== KeyType.Down) { return; }
    const ctrl = event.getModifierKeyState?.(['Ctrl']) === true;
    const reverse = event.getModifierKeyState?.(['Shift']) === true;
    if (ctrl && event.keyCode === KeyCode.KEYCODE_A) {
      this.pointer(12);
    } else if (ctrl && event.keyCode === KeyCode.KEYCODE_C) {
      this.pointer(6);
    } else if (ctrl && event.keyCode === KeyCode.KEYCODE_F) {
      this.setFindOpen(true);
    } else if (event.keyCode === KeyCode.KEYCODE_ESCAPE) {
      this.closeFindAndSelection();
    } else if (this.findOpen && (event.keyCode === KeyCode.KEYCODE_F3 ||
        event.keyCode === KeyCode.KEYCODE_ENTER || event.keyCode === KeyCode.KEYCODE_NUMPAD_ENTER)) {
      this.controller.stepFind(reverse);
    } else {
      return;
    }
    event.stopPropagation();
  }

  private touch(event: TouchEvent): void {
    if (event.source === SourceType.Mouse) { return; }
    if (event.type === TouchType.Cancel) { this.pointer(5); return; }
    const finger = event.changedTouches[0];
    if (!finger) { return; }
    if (event.type === TouchType.Down) { this.pointer(9, finger.x, finger.y); }
    else if (event.type === TouchType.Move) { this.pointer(10, finger.x, finger.y); }
    else if (event.type === TouchType.Up) { this.pointer(11, finger.x, finger.y); }
  }

  private wheel(x: number, y: number): void {
    if (this.session && (x !== 0 || y !== 0)) {
      this.lastClickTime = -1;
      if (this.mouseDown) { this.mouseMoved = true; }
      bridge.wheel(this.session, this.rendererSurface.pixels(x), this.rendererSurface.pixels(y));
    }
  }

  private pointer(kind: number, x: number = 0, y: number = 0): void {
    if (this.session) {
      bridge.pointer(this.session, kind, this.rendererSurface.pixels(x), this.rendererSurface.pixels(y));
    }
  }

  private nearMousePoint(x: number, y: number, x0: number, y0: number): boolean {
    const dx = x - x0;
    const dy = y - y0;
    return dx * dx + dy * dy <= 25;
  }

  private cancelMouse(): void {
    this.mouseDown = false;
    this.mouseLeftSurface = false;
    this.lastClickTime = -1;
    this.pointer(5);
  }

  private mouse(event: MouseEvent): void {
    // ArkUI x/y are already local to the XComponent in vp, including floating windows.
    if (event.action === MouseAction.Press && event.button === MouseButton.Left) {
      this.focus(this.documentFocus);
      this.mouseDown = true;
      this.mouseLeftSurface = false;
      this.mousePressX = event.x;
      this.mousePressY = event.y;
      this.mousePressTime = event.timestamp;
      this.mouseMoved = false;
      this.pointer(1, event.x, event.y);
    } else if (event.action === MouseAction.Release && event.button === MouseButton.Left) {
      const duration = event.timestamp - this.mousePressTime;
      const click = this.mouseDown && !this.mouseMoved && duration >= 0 && duration <= 400000000 &&
        this.nearMousePoint(event.x, event.y, this.mousePressX, this.mousePressY);
      this.mouseDown = false;
      this.mouseLeftSurface = false;
      this.pointer(2, event.x, event.y);
      // ArkUI event timestamps use nanoseconds; use viewport units for travel.
      const interval = event.timestamp - this.lastClickTime;
      if (click && this.lastClickTime >= 0 && interval > 0 && interval <= 500000000 &&
        this.nearMousePoint(event.x, event.y, this.lastClickX, this.lastClickY)) {
        this.lastClickTime = -1;
        this.pointer(14, event.x, event.y);
      } else {
        this.lastClickTime = click ? event.timestamp : -1;
        this.lastClickX = event.x;
        this.lastClickY = event.y;
      }
    } else if (event.action === MouseAction.Move) {
      // Wheel-adjacent moves can omit Left. Recover a missed release only
      // after leaving the reader, not during a drag inside the document.
      if (this.mouseDown && this.mouseLeftSurface && event.x >= 0 && event.x < this.areaW &&
        event.y >= 0 && event.y < this.areaH) {
        if (event.pressedButtons && !event.pressedButtons.includes(MouseButton.Left)) {
          this.cancelMouse();
        } else {
          this.mouseLeftSurface = false;
        }
      }
      if (this.mouseDown && !this.nearMousePoint(event.x, event.y, this.mousePressX, this.mousePressY)) {
        this.mouseMoved = true;
      }
      this.pointer(0, event.x, event.y);
    }
  }

  private pan(event: GestureEvent): void {
    if (event.source === SourceType.Mouse) { return; }
    const dx = this.lastPanX - event.offsetX;
    const dy = this.lastPanY - event.offsetY;
    this.lastPanX = event.offsetX;
    this.lastPanY = event.offsetY;
    if (Math.abs(dx) > Math.abs(dy)) { this.wheel(dx, 0); }
    else { this.wheel(0, dy); }
  }


  @Builder
  virtualDocument() {
    Stack({ alignContent: Alignment.TopStart }) {
      ForEach(this.virtualNodes, (node: VirtualReaderNode) => {
        VirtualReaderElement({ node: node, prefix: this.documentFocus,
          activate: (item: VirtualReaderNode): void => { this.virtualAccessibility.activate(item); } });
      }, (node: VirtualReaderNode): string => node.key);
    }.width('100%').height('100%')
  }

  build() {
    Column() {
      if (this.findOpen) {
        ReaderFindBar({ query: this.findQuery, caption: this.findCaption(),
          hasMatches: this.findResult.total > 0, dark: this.dark, focusId: this.findFocus,
          onEdit: (query: string): void => { this.findText(query); },
          onStep: (previous: boolean): void => { this.controller.stepFind(previous); },
          onClose: (): void => { this.closeFindAndSelection(); }
        });
      }
      Stack({ alignContent: Alignment.TopStart }) {
        Stack({ alignContent: Alignment.TopStart }) {
        XComponent({ type: XComponentType.SURFACE, controller: this.rendererSurface })
        .width('100%').height('100%')
        .id(this.documentFocus).focusable(true).defaultFocus(true)
        .onKeyEvent((event: KeyEvent) => { this.documentKey(event); })
        .onBlur(() => { this.cancelMouse(); })
        .onSizeChange((_old: SizeOptions, next: SizeOptions) => {
          const width = Number(next.width);
          const height = Number(next.height);
          this.onViewport(width);
          if (this.areaW !== width || this.areaH !== height) {
            this.areaW = width; this.areaH = height;
            this.selection = new SelectionFrame();
          }
          this.rendererSurface.onArea(width, height);
        })
        .onTouch((event: TouchEvent) => { this.touch(event); })
        .onMouse((event: MouseEvent) => { this.mouse(event); })
        .onHover((hovered: boolean) => {
          if (!hovered) {
            if (this.mouseDown) { this.mouseLeftSurface = true; }
            else { this.pointer(5); }
          }
        })
        .onAxisEvent((event: AxisEvent) => {
          this.wheel(event.getHorizontalAxisValue(), event.getVerticalAxisValue());
        })
        .onClick((event: ClickEvent) => {
          if (event.source !== SourceType.Mouse) { this.pointer(3, event.x, event.y); }
        })
        .gesture(GestureGroup(GestureMode.Parallel,
          PanGesture({ fingers: 1, direction: PanDirection.All, distance: 5 })
            .allowedTypes([SourceTool.Finger, SourceTool.Pen])
            .onActionStart((event: GestureEvent) => {
              // A touch pan cancels touch press, never the left-button drag.
              if (event.source !== SourceType.Mouse) { this.lastPanX = 0; this.lastPanY = 0; this.pointer(5); }
            })
            .onActionUpdate((event: GestureEvent) => { this.pan(event); }),
          LongPressGesture({ repeat: false, duration: 400 })
            .allowedTypes([SourceTool.Finger, SourceTool.Pen])
            .onAction((event: GestureEvent) => {
              const finger = event.fingerList[0];
              if (finger && event.source !== SourceType.Mouse) { this.pointer(4, finger.localX, finger.localY); }
            })));
        }.width('100%').height('100%').accessibilityVirtualNode(this.virtualDocument)
        if (this.selection.start) {
          SelectionGrip({ kind: 7, pointX: this.selection.start.x, pointY: this.selection.start.y,
            viewW: this.selection.width, viewH: this.selection.height,
            onGrip: (kind: number, x: number, y: number): void => this.pointer(kind, x, y),
            onGrab: (grabbed: boolean): void => { this.gripGrabbed = grabbed; } });
        }
        if (this.selection.end) {
          SelectionGrip({ kind: 8, pointX: this.selection.end.x, pointY: this.selection.end.y,
            viewW: this.selection.width, viewH: this.selection.height,
            onGrip: (kind: number, x: number, y: number): void => this.pointer(kind, x, y),
            onGrab: (grabbed: boolean): void => { this.gripGrabbed = grabbed; } });
        }
        if ((this.selection.start || this.selection.end) && !this.gripGrabbed) {
          Button('复制').width(COPY_WIDTH).height(COPY_HEIGHT).fontSize(15)
            .fontColor(this.dark ? '#F4F7FC' : '#202529')
            .backgroundColor(this.dark ? '#373D47' : '#F3F6FB')
            .position({ x: copyLeft(this.selection), y: copyTop(this.selection) })
            .id('jade-copy-selection').onClick(() => { this.pointer(6); });
        }
      }.width('100%').layoutWeight(1).clip(true);
    }.width('100%').height('100%')
      .keyboardShortcut('f', [ModifierKey.CTRL], () => { this.setFindOpen(true); });
  }
}
