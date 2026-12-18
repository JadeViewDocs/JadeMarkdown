import { accessibility } from '@kit.AccessibilityKit';
import { UIContext } from '@kit.ArkUI';
import bridge from 'libjademarkdown.so';
import { focusAfterVirtualLayout, scrollAfterVirtualLayout } from './VirtualReaderFocus';

const SCROLL_SETTLE_MS: number = 100;

// Internal bounded projection; the example and ArkTS don't own Markdown or layout.
enum VirtualRole {
  Heading = 1,
  Link = 2,
  CodeCopy = 3,
  Image = 4,
  ListItem = 5,
  Table = 6,
  TableCell = 7,
  Task = 8,
  CodeTitle = 11,
  BlockQuote = 12
}

interface SourceEntry {
  block: string;
  part: string;
  fragment: string;
  role: number;
  heading: number;
  action: number;
  checked: number;
  label: string;
  parentBlock?: string;
  parentPart?: string;
  listDepth?: number;
  listOrdinal?: string;
  quoteDepth?: number;
  positionInSet?: number;
  setSize?: number;
  tableRows?: number;
  tableColumns?: number;
  cellRow?: number;
  cellColumn?: number;
  cellHeader?: boolean;
}

interface WireFrame {
  document: string;
  lease: string;
  replace: boolean;
  items: SourceEntry[];
  rects: number[][];
  beforeBlock?: string;
  beforePart?: string;
  beforeFragment?: string;
  afterBlock?: string;
  afterPart?: string;
  afterFragment?: string;
  scrolled?: boolean;
  focusSequence?: string;
  focusBlock?: string;
  focusPart?: string;
  focusFragment?: string;
}

interface Continuation {
  document: string;
  lease: string;
  sequence: string;
  scheduled: boolean;
}

@Observed
export class VirtualReaderNode {
  key: string;
  document: string;
  block: string;
  part: string;
  fragment: string;
  role: number = 0;
  heading: number = 0;
  action: number = 0;
  checked: number = -1;
  label: string = '';
  parentKey: string = '';
  listDepth: number = 0;
  listOrdinal: string = '';
  quoteDepth: number = 0;
  positionInSet: number = 0;
  setSize: number = 0;
  tableRows: number = 0;
  tableColumns: number = 0;
  cellRow: number = 0;
  cellColumn: number = 0;
  cellHeader: boolean = false;
  canReadBefore: boolean = false;
  canReadAfter: boolean = false;
  x: number = 0;
  y: number = 0;
  width: number = 0;
  height: number = 0;

  constructor(document: string, item: SourceEntry) {
    this.document = document;
    this.block = item.block;
    this.part = item.part;
    this.fragment = item.fragment;
    this.key = document + ':' + item.block + ':' + item.part + ':' + item.fragment;
    this.updateSemantics(item);
  }

  updateSemantics(item: SourceEntry): void {
    this.role = item.role;
    this.heading = item.heading;
    this.action = item.action;
    this.checked = item.checked;
    this.label = item.label;
    this.parentKey = item.parentBlock !== undefined && item.parentPart !== undefined ?
      this.document + ':' + item.parentBlock + ':' + item.parentPart + ':0' : '';
    this.listDepth = item.listDepth ?? 0;
    this.listOrdinal = item.listOrdinal ?? '';
    this.quoteDepth = item.quoteDepth ?? 0;
    this.positionInSet = item.positionInSet ?? 0;
    this.setSize = item.setSize ?? 0;
    this.tableRows = item.tableRows ?? 0;
    this.tableColumns = item.tableColumns ?? 0;
    this.cellRow = item.cellRow ?? 0;
    this.cellColumn = item.cellColumn ?? 0;
    this.cellHeader = item.cellHeader ?? false;
  }

  bounds(rect: number[], density: number): void {
    this.x = rect[0] / density;
    this.y = rect[1] / density;
    this.width = (rect[2] - rect[0]) / density;
    this.height = (rect[3] - rect[1]) / density;
  }
}

export class VirtualReaderAccessibility {
  private session?: object;
  private context?: UIContext;
  private prefix: string = '';
  private document: string = '';
  private pending?: Continuation;
  private scrollTimer: number = -1;
  private scrollDeadline: number = 0;
  private before?: VirtualReaderNode;
  private after?: VirtualReaderNode;
  private sequence: number = 0;
  private deadline: number = -1;
  private visible: boolean = false;
  private enabled: boolean = false;
  private reader: boolean = false;
  private auxiliary: boolean = false;
  private watchingReader: boolean = false;
  private watchingAuxiliary: boolean = false;
  private lease: string = '';
  private nodes: VirtualReaderNode[] = [];
  private update?: (nodes: VirtualReaderNode[]) => void;
  private readonly readerChanged = (value: boolean): void => { this.reader = value; this.sync(); };
  private readonly auxiliaryChanged = (value: boolean): void => { this.auxiliary = value; this.sync(); };

  bind(session: object, context: UIContext, prefix: string, update: (nodes: VirtualReaderNode[]) => void): void {
    this.session = session;
    this.context = context;
    this.prefix = prefix;
    this.update = update;
    try {
      accessibility.on('screenReaderStateChange', this.readerChanged);
      this.watchingReader = true;
      this.reader = accessibility.isScreenReaderOpenSync();
    } catch (_error) { /* No system service information on this device. */ }
    try {
      accessibility.on('accessibilityStateChange', this.auxiliaryChanged);
      this.watchingAuxiliary = true;
      this.auxiliary = accessibility.isOpenAccessibilitySync();
    } catch (_error) { /* No detectable auxiliary service. */ }
  }

  unbind(): void {
    this.setVisible(false);
    if (this.watchingReader) {
      try { accessibility.off('screenReaderStateChange', this.readerChanged); } catch (_error) {}
    }
    if (this.watchingAuxiliary) {
      try { accessibility.off('accessibilityStateChange', this.auxiliaryChanged); } catch (_error) {}
    }
    this.watchingReader = false;
    this.watchingAuxiliary = false;
    this.reader = false;
    this.auxiliary = false;
    this.session = undefined;
    this.context = undefined;
    this.update = undefined;
  }

  setVisible(value: boolean): void { this.visible = value; this.sync(); }

  private sync(): void {
    const session = this.session;
    if (!session) { return; }
    const demand = this.visible && (this.reader || this.auxiliary);
    if (demand === this.enabled) { return; }
    if (!demand) {
      this.cancelContinuation();
      this.cancelScrollEvent();
    }
    this.enabled = demand;
    const lease: string = bridge.virtualAccessibility(session, demand);
    this.lease = lease;
    if (!demand) {
      this.document = '';
      this.setEdges(undefined, undefined);
      this.nodes = [];
      this.update?.(this.nodes);
    }
  }

  private setEdges(before?: VirtualReaderNode, after?: VirtualReaderNode): void {
    if (before !== this.before) {
      if (this.before) { this.before.canReadBefore = false; }
      this.before = before;
      if (before) { before.canReadBefore = true; }
    }
    if (after !== this.after) {
      if (this.after) { this.after.canReadAfter = false; }
      this.after = after;
      if (after) { after.canReadAfter = true; }
    }
  }

  private findNode(block?: string, part?: string, fragment?: string): VirtualReaderNode | undefined {
    if (block === undefined || part === undefined || fragment === undefined) { return undefined; }
    const key: string = this.document + ':' + block + ':' + part + ':' + fragment;
    return this.nodes.find((node: VirtualReaderNode): boolean => node.key === key);
  }

  private releaseContinuation(): Continuation | undefined {
    const pending = this.pending;
    this.pending = undefined;
    if (this.deadline >= 0) { clearTimeout(this.deadline); this.deadline = -1; }
    return pending;
  }

  cancelContinuation(): void {
    const pending = this.releaseContinuation();
    const session = this.session;
    if (pending && session) {
      bridge.virtualAccessibilityCancel(session, pending.document, pending.lease, pending.sequence);
    }
  }

  continueFrom(node: VirtualReaderNode, forward: boolean): void {
    const session = this.session;
    if (!session || !this.enabled || !this.visible || this.pending ||
        node !== (forward ? this.after : this.before)) { return; }
    this.sequence = this.sequence % 0xFFFFFFFF + 1;
    const pending: Continuation = {
      document: this.document, lease: this.lease, sequence: this.sequence.toString(), scheduled: false
    };
    if (!bridge.virtualAccessibilityReveal(session, pending.document,
      pending.lease, node.block, node.part, node.fragment, forward, pending.sequence)) { return; }
    this.pending = pending;
    // Bound the lifetime of a request if the surface disappears before its acknowledgement.
    this.deadline = setTimeout((): void => { this.cancelContinuation(); }, 2000);
  }

  private cancelScrollEvent(): void {
    if (this.scrollTimer >= 0) {
      clearTimeout(this.scrollTimer);
      this.scrollTimer = -1;
    }
  }

  private receiveScroll(wire: WireFrame): void {
    const context = this.context;
    if (!wire.scrolled || !context) { return; }
    const document = wire.document;
    const lease = wire.lease;
    const stillCurrent = (): boolean => this.enabled && this.visible &&
      this.context === context && this.document === document && this.lease === lease;
    if (wire.focusSequence && wire.focusBlock !== undefined) {
      // Explicit read-next/previous already presented its destination.
      // Report it alongside the normal focus receipt, not after touch settle.
      this.cancelScrollEvent();
      scrollAfterVirtualLayout(context, stillCurrent);
      return;
    }
    this.settleScroll(stillCurrent, (): void => { scrollAfterVirtualLayout(context, stillCurrent); });
  }

  nativeManualScroll(): void {
    const session = this.session;
    const lease = this.lease;
    if (!session || !this.enabled || !this.visible) { return; }
    this.settleScroll((): boolean => this.enabled && this.visible && this.session === session && this.lease === lease,
      (): void => { bridge.nativeScrollComplete(session); });
  }

  cancelNativeScroll(): void { this.cancelScrollEvent(); }

  private settleScroll(stillCurrent: () => boolean, notify: () => void): void {
    // Touch and wheel use the same worker and have no shared end signal.
    // Coalesce committed movements using one trailing timer.
    this.scrollDeadline = Date.now() + SCROLL_SETTLE_MS;
    if (this.scrollTimer >= 0) { return; }
    const settled: () => void = (): void => {
      this.scrollTimer = -1;
      if (!stillCurrent()) { return; }
      const remaining = this.scrollDeadline - Date.now();
      if (remaining > 0) {
        this.scrollTimer = setTimeout(settled, remaining);
      } else {
        notify();
      }
    };
    this.scrollTimer = setTimeout(settled, SCROLL_SETTLE_MS);
  }

  private receiveFocus(wire: WireFrame): void {
    const pending = this.pending;
    if (!pending || pending.scheduled || pending.document !== wire.document ||
        pending.lease !== wire.lease || pending.sequence !== wire.focusSequence) { return; }
    const target = this.findNode(wire.focusBlock, wire.focusPart, wire.focusFragment);
    const context = this.context;
    if (!context || !target) { this.releaseContinuation(); return; }
    pending.scheduled = true;
    focusAfterVirtualLayout(context, this.prefix + '-ax-' + target.key, (): boolean => {
      if (this.pending !== pending) { return false; }
      this.releaseContinuation();
      return this.enabled && this.visible && this.document === pending.document && this.lease === pending.lease &&
        this.findNode(target.block, target.part, target.fragment) === target && target.width > 0 && target.height > 0;
    });
  }

  accept(raw: string, density: number): void {
    if (!this.enabled || !Number.isFinite(density) || density <= 0) { return; }
    const wire: WireFrame = JSON.parse(raw) as WireFrame;
    if (wire.lease !== this.lease || wire.rects.length > 128) { return; }
    if (wire.document !== this.document) {
      this.cancelContinuation();
      this.cancelScrollEvent();
      this.document = wire.document;
      this.setEdges(undefined, undefined);
    }
    if (wire.replace) {
      if (wire.items.length !== wire.rects.length) { return; }
      const byKey: Map<string, VirtualReaderNode> = new Map();
      this.nodes.forEach((node: VirtualReaderNode) => { byKey.set(node.key, node); });
      this.nodes = wire.items.map((item: SourceEntry): VirtualReaderNode => {
        const key = wire.document + ':' + item.block + ':' + item.part + ':' + item.fragment;
        const kept = byKey.get(key);
        if (!kept) { return new VirtualReaderNode(wire.document, item); }
        kept.updateSemantics(item);
        return kept;
      });
    }
    if (wire.rects.length !== this.nodes.length) { return; }
    this.nodes.forEach((node: VirtualReaderNode, i: number) => { node.bounds(wire.rects[i], density); });
    this.setEdges(this.findNode(wire.beforeBlock, wire.beforePart, wire.beforeFragment),
      this.findNode(wire.afterBlock, wire.afterPart, wire.afterFragment));
    if (wire.replace) { this.update?.(this.nodes); }
    this.receiveScroll(wire);
    this.receiveFocus(wire);
  }

  activate(node: VirtualReaderNode): void {
    const session = this.session;
    if (session && this.enabled && node.action > 0) {
      bridge.virtualAccessibilityAction(session, node.document, this.lease,
        node.block, node.part, node.fragment, node.action);
    }
  }
}

@Component
export struct VirtualReaderElement {
  @ObjectLink node: VirtualReaderNode;
  prefix: string = '';
  activate: (node: VirtualReaderNode) => void = () => {};
  resume: (node: VirtualReaderNode, forward: boolean) => void = () => {};

  private readingActions(): AccessibilityCustomAction[] | undefined {
    if (!this.node.canReadBefore && !this.node.canReadAfter) { return undefined; }
    const actions: AccessibilityCustomAction[] = [];
    if (this.node.canReadBefore) {
      actions.push({ name: '继续向上阅读', onAction: () => { this.resume(this.node, false); } });
    }
    if (this.node.canReadAfter) {
      actions.push({ name: '继续向下阅读', onAction: () => { this.resume(this.node, true); } });
    }
    return actions;
  }

  private name(): string {
    if (this.node.role === VirtualRole.Task && !this.node.label) { return '任务'; }
    if (this.node.role === VirtualRole.TableCell && !this.node.label) { return '空白单元格'; }
    if (this.node.listOrdinal && (this.node.role === VirtualRole.ListItem || this.node.role === VirtualRole.Task)) {
      return this.node.listOrdinal + '. ' + this.node.label;
    }
    return this.node.label;
  }

  private contextDescription(): string {
    if (this.node.role === VirtualRole.Heading && this.node.heading > 0) {
      return this.node.heading + '级标题';
    }
    if (this.node.role === VirtualRole.TableCell) {
      // ArkTS exposes GRID_ITEM, not a public table-header relationship.
      return (this.node.cellHeader ? '表头，' : '') +
        '第' + (this.node.cellRow + 1) + '行，第' + (this.node.cellColumn + 1) + '列';
    }
    if ((this.node.role === VirtualRole.ListItem || this.node.role === VirtualRole.Task) &&
        this.node.listDepth > 1) {
      return '第' + this.node.listDepth + '层列表';
    }
    if (this.node.role === VirtualRole.BlockQuote && this.node.quoteDepth > 0) {
      return this.node.quoteDepth === 1 ? '引用' : '第' + this.node.quoteDepth + '层引用';
    }
    // Do not announce a total until the shared parser marks collection
    // membership complete across its image/table split points.
    return '';
  }

  private readOnlyRole(): AccessibilityRoleType {
    if (this.node.role === VirtualRole.Image) { return AccessibilityRoleType.IMAGE; }
    if (this.node.role === VirtualRole.ListItem) { return AccessibilityRoleType.LIST_ITEM; }
    if (this.node.role === VirtualRole.TableCell) { return AccessibilityRoleType.GRID_ITEM; }
    if (this.node.role === VirtualRole.CodeTitle) { return AccessibilityRoleType.TEXT; }
    return AccessibilityRoleType.ROLE_NONE;
  }

  build() {
    if ((this.node.role === VirtualRole.Link && this.node.action === 1) ||
        (this.node.role === VirtualRole.CodeCopy && this.node.action === 2)) {
      Text(this.node.label)
        .id(this.prefix + '-ax-' + this.node.key)
        .width(this.node.width).height(this.node.height)
        .position({ x: this.node.x, y: this.node.y })
        .accessibilityLevel('yes')
        .accessibilityCustomActions(this.readingActions())
        .accessibilityText(this.node.label)
        .accessibilityRole(this.node.role === VirtualRole.Link ?
          AccessibilityRoleType.HYPERLINK : AccessibilityRoleType.BUTTON)
        .onClick(() => { this.activate(this.node); })
    } else if (this.node.role === VirtualRole.Task && this.node.checked >= 0) {
      // A Markdown task is a read-only source state, not an actionable toggle.
      Text(this.node.label)
        .id(this.prefix + '-ax-' + this.node.key)
        .width(this.node.width).height(this.node.height)
        .position({ x: this.node.x, y: this.node.y })
        .accessibilityLevel('yes')
        .accessibilityCustomActions(this.readingActions())
        .accessibilityText(this.name())
        .accessibilityRole(AccessibilityRoleType.CHECKBOX)
        .accessibilityChecked(this.node.checked === 1)
        .accessibilityDescription(this.contextDescription())
    } else if (this.node.role !== VirtualRole.Table) {
      // A full table rectangle would overlap every cell. Transport the
      // structural parent without making it a separate focus stop.
      Text(this.node.label)
        .id(this.prefix + '-ax-' + this.node.key)
        .width(this.node.width).height(this.node.height)
        .position({ x: this.node.x, y: this.node.y })
        .accessibilityLevel('yes')
        .accessibilityCustomActions(this.readingActions())
        .accessibilityText(this.name())
        .accessibilityRole(this.readOnlyRole())
        .accessibilityDescription(this.contextDescription())
    }
  }
}
