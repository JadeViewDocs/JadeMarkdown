import { pasteboard } from '@kit.BasicServicesKit';
import { common } from '@kit.AbilityKit';
import { util } from '@kit.ArkTS';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { KeyCode } from '@kit.InputKit';
import bridge from 'libjademarkdown.so';
import { ReaderSurface } from './ReaderSurface';
import { HarmonyReaderInput } from './HarmonyReaderInput';
import { VirtualReaderAccessibility, VirtualReaderElement, VirtualReaderNode } from './VirtualReaderAccessibility';
import { ReaderFindBar } from './ReaderFindBar';
import { COPY_HEIGHT, COPY_WIDTH, copyLeft, copyTop, SelectionFrame, SelectionGrip, SelectionRange } from './SelectionChrome';

function rawProbe(): boolean { return AppStorage.get<boolean>('jadeClipboardProbe') === true; }

interface NativeReaderSurfaceOptions extends XComponentOptions {
  id: string;
  libraryname: string;
}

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
  @Prop experimentalNativeAccessibility: boolean = false;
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
  private readonly readerInput: HarmonyReaderInput = new HarmonyReaderInput(this.rendererSurface);
  private readonly virtualAccessibility: VirtualReaderAccessibility = new VirtualReaderAccessibility();
  private readonly documentFocus: string = 'jade-document-' + String(nextFocusId++);
  private readonly findFocus: string = 'jade-find-query-' + this.documentFocus;
  private readonly focusDocumentFromPointer = (): void => { this.focus(this.documentFocus); };
  private session?: object;
  private areaW: number = 0;
  private areaH: number = 0;

  aboutToAppear(): void {
    const session: object = bridge.create((kind: number, text: string) => { this.readerEvent(kind, text); });
    this.session = session;
    this.rendererSurface.bind(session, this.getUIContext());
    this.readerInput.bind(session);
    this.virtualAccessibility.bind(session, this.getUIContext(), this.documentFocus,
      (nodes: VirtualReaderNode[]): void => { this.virtualNodes = nodes; });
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
    this.readerInput.unbind();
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
    else { this.readerInput.cancelMouse(); }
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
    if (kind === 11) {
      this.virtualAccessibility.nativeManualScroll();
      return;
    }
    if (kind === 13) {
      if (this.experimentalNativeAccessibility) { this.readerInput.nativeMouse(text, this.focusDocumentFromPointer); }
      return;
    }
    if (kind === 12) {
      this.virtualAccessibility.cancelNativeScroll();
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
      if (open) { this.virtualAccessibility.cancelContinuation(); }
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
    this.readerInput.pointer(13);
    this.setFindOpen(false);
  }

  private documentKey(event: KeyEvent): void {
    if (!this.active || event.type !== KeyType.Down) { return; }
    const ctrl = event.getModifierKeyState?.(['Ctrl']) === true;
    const reverse = event.getModifierKeyState?.(['Shift']) === true;
    if (ctrl && event.keyCode === KeyCode.KEYCODE_A) {
      this.readerInput.pointer(12);
    } else if (ctrl && event.keyCode === KeyCode.KEYCODE_C) {
      this.readerInput.pointer(6);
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

  @Builder
  virtualDocument() {
    Stack({ alignContent: Alignment.TopStart }) {
      ForEach(this.virtualNodes, (node: VirtualReaderNode) => {
        VirtualReaderElement({ node: node, prefix: this.documentFocus,
          activate: (item: VirtualReaderNode): void => { this.virtualAccessibility.activate(item); },
          resume: (item: VirtualReaderNode, forward: boolean): void => {
            this.virtualAccessibility.continueFrom(item, forward);
          }
        });
      }, (node: VirtualReaderNode): string => node.key);
    }.width('100%').height('100%')
  }

  private surfaceOptions(native: boolean): XComponentOptions {
    if (native) {
      const options: NativeReaderSurfaceOptions = { id: this.documentFocus, libraryname: 'jademarkdown',
        type: XComponentType.SURFACE, controller: this.rendererSurface };
      return options;
    }
    return { type: XComponentType.SURFACE, controller: this.rendererSurface };
  }

  @Builder
  readerSurfaceView(native: boolean) {
    XComponent(this.surfaceOptions(native))
    .width('100%').height('100%')
    .id(this.documentFocus).focusable(true).defaultFocus(true)
    .onLoad(() => {
      if (native && this.session) {
        const ui = this.getUIContext();
        const node = ui.getFrameNodeById(this.documentFocus);
        const surfaceId = bridge.nativeAccessibilityHost(this.session, this.documentFocus,
          node, ui.vp2px(1), ui.fp2px(1) / ui.vp2px(1),
          0, 0);
        if (surfaceId) { this.rendererSurface.onSurfaceCreated(surfaceId); }
      }
    })
    .onKeyEvent((event: KeyEvent) => { this.documentKey(event); })
    .onBlur(() => { this.readerInput.cancelMouse(); })
    .onSizeChange((_old: SizeOptions, next: SizeOptions) => {
      const width = Number(next.width);
      const height = Number(next.height);
      this.onViewport(width);
      if (this.areaW !== width || this.areaH !== height) {
        this.areaW = width; this.areaH = height;
        this.readerInput.setArea(width, height);
        this.selection = new SelectionFrame();
      }
      this.rendererSurface.onArea(width, height);
    })
    .onTouch((event: TouchEvent) => { this.readerInput.touch(event); })
    .onMouse((event: MouseEvent) => {
          if (!native) { this.readerInput.mouse(event, this.focusDocumentFromPointer); }
        })
    .onHover((hovered: boolean) => { if (!native) { this.readerInput.hover(hovered); } })
    .onAxisEvent((event: AxisEvent) => {
      this.readerInput.wheel(event.getHorizontalAxisValue(), event.getVerticalAxisValue());
    })
    .onClick((event: ClickEvent) => { this.readerInput.click(event); })
    .gesture(GestureGroup(GestureMode.Parallel,
      PanGesture({ fingers: 1, direction: PanDirection.All, distance: 5 })
        .allowedTypes([SourceTool.Finger, SourceTool.Pen])
        .onActionStart((event: GestureEvent) => { this.readerInput.startPan(event); })
        .onActionUpdate((event: GestureEvent) => { this.readerInput.pan(event); }),
      LongPressGesture({ repeat: false, duration: 400 })
        .allowedTypes([SourceTool.Finger, SourceTool.Pen])
        .onAction((event: GestureEvent) => { this.readerInput.longPress(event); })));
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
        if (this.experimentalNativeAccessibility) {
          Stack({ alignContent: Alignment.TopStart }) {
            this.readerSurfaceView(true);
          }.width('100%').height('100%')
        } else {
          Stack({ alignContent: Alignment.TopStart }) {
            this.readerSurfaceView(false);
          }.width('100%').height('100%').accessibilityVirtualNode(this.virtualDocument)
        }
        if (this.selection.start) {
          SelectionGrip({ kind: 7, pointX: this.selection.start.x, pointY: this.selection.start.y,
            viewW: this.selection.width, viewH: this.selection.height,
            onGrip: (kind: number, x: number, y: number): void => this.readerInput.pointer(kind, x, y),
            onGrab: (grabbed: boolean): void => { this.gripGrabbed = grabbed; } });
        }
        if (this.selection.end) {
          SelectionGrip({ kind: 8, pointX: this.selection.end.x, pointY: this.selection.end.y,
            viewW: this.selection.width, viewH: this.selection.height,
            onGrip: (kind: number, x: number, y: number): void => this.readerInput.pointer(kind, x, y),
            onGrab: (grabbed: boolean): void => { this.gripGrabbed = grabbed; } });
        }
        if ((this.selection.start || this.selection.end) && !this.gripGrabbed) {
          Button('复制').width(COPY_WIDTH).height(COPY_HEIGHT).fontSize(15)
            .fontColor(this.dark ? '#F4F7FC' : '#202529')
            .backgroundColor(this.dark ? '#373D47' : '#F3F6FB')
            .position({ x: copyLeft(this.selection), y: copyTop(this.selection) })
            .id('jade-copy-selection').onClick(() => { this.readerInput.pointer(6); });
        }
      }.width('100%').layoutWeight(1).clip(true);
    }.width('100%').height('100%')
      .keyboardShortcut('f', [ModifierKey.CTRL], () => { this.setFindOpen(true); });
  }
}
