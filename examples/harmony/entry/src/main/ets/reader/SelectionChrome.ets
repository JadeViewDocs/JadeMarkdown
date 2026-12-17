class Grip {
  x: number = 0;
  y: number = 0;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}

// Read-only, document-relative boundaries for optional host observers.
// Offsets are UTF-16 in the rendered region, not bytes in the Markdown source.
export class SelectionRange {
  startBlock: number = 0;
  startCell: number = 0;
  startOffset: number = 0;
  endBlock: number = 0;
  endCell: number = 0;
  endOffset: number = 0;

  key(): string {
    return [this.startBlock, this.startCell, this.startOffset,
      this.endBlock, this.endCell, this.endOffset].join(',');
  }
}

export class SelectionFrame {
  range?: SelectionRange;
  width: number = 0;
  height: number = 0;
  start?: Grip;
  end?: Grip;

  static read(raw: string, width: number, height: number, density: number): SelectionFrame | undefined {
    const fields = raw.split(',').map((value: string): number => Number(value));
    if (fields.length !== 13 || fields.some((value: number): boolean => !Number.isFinite(value)) ||
        fields[0] !== width || fields[1] !== height || Math.abs(fields[2] - density) > 0.001 ||
        density <= 0) {
      return undefined;
    }
    const next = new SelectionFrame();
    next.width = width / density;
    next.height = height / density;
    if (fields[3] >= 0 && fields[4] >= 0) { next.start = new Grip(fields[3] / density, fields[4] / density); }
    if (fields[5] >= 0 && fields[6] >= 0) { next.end = new Grip(fields[5] / density, fields[6] / density); }
    const range = new SelectionRange();
    range.startBlock = fields[7];
    range.startCell = fields[8];
    range.startOffset = fields[9];
    range.endBlock = fields[10];
    range.endCell = fields[11];
    range.endOffset = fields[12];
    next.range = range;
    return next;
  }
}

const GRIP_SIZE = 44;
export const COPY_WIDTH = 76;
export const COPY_HEIGHT = 36;

function clamp(value: number, limit: number): number {
  return Math.min(Math.max(0, limit), Math.max(0, value));
}

export function copyLeft(frame: SelectionFrame): number {
  const a = frame.start ?? frame.end;
  const b = frame.end ?? a;
  return a && b ? clamp((a.x + b.x - COPY_WIDTH) * 0.5, frame.width - COPY_WIDTH) : 0;
}

export function copyTop(frame: SelectionFrame): number {
  const a = frame.start ?? frame.end;
  const b = frame.end ?? a;
  if (!a || !b) { return 0; }
  const top = Math.min(a.y, b.y);
  return clamp(top > 64 ? top - 62 : Math.max(a.y, b.y) + 25, frame.height - COPY_HEIGHT);
}

@Component
export struct SelectionGrip {
  @Prop pointX: number = 0;
  @Prop pointY: number = 0;
  @Prop viewW: number = 0;
  @Prop viewH: number = 0;
  @Prop kind: number = 7;
  onGrip: (kind: number, x: number, y: number) => void = () => {};
  onGrab: (grabbed: boolean) => void = () => {};
  private dx: number = 0;
  private dy: number = 0;

  private left(): number { return clamp(this.pointX - GRIP_SIZE / 2, this.viewW - GRIP_SIZE); }
  private top(): number { return clamp(this.pointY - 4, this.viewH - GRIP_SIZE); }

  build() {
    Stack({ alignContent: Alignment.TopStart }) {
      Column() {
        Row().width(2).height(6).backgroundColor('#0A59F7');
        Circle({ width: 12, height: 12 }).fill('#0A59F7');
      }.width(12).position({
        x: clamp(this.pointX - this.left() - 6, GRIP_SIZE - 12),
        y: clamp(this.pointY - this.top(), GRIP_SIZE - 18)
      }).hitTestBehavior(HitTestMode.None);
    }.width(GRIP_SIZE).height(GRIP_SIZE)
      .position({ x: this.left(), y: this.top() })
      .id(this.kind === 7 ? 'jade-start-grip' : 'jade-end-grip')
      .accessibilityText(this.kind === 7 ? '选区起点' : '选区终点')
      .hitTestBehavior(HitTestMode.Block)
      .gesture(PanGesture({ fingers: 1, distance: 2 })
        .onActionStart((event: GestureEvent) => {
          const finger = event.fingerList[0];
          if (finger) {
            this.dx = this.pointX - finger.globalX;
            this.dy = this.pointY - 4 - finger.globalY;
            this.onGrab(true);
          }
        })
        .onActionUpdate((event: GestureEvent) => {
          const finger = event.fingerList[0];
          if (finger) { this.onGrip(this.kind, this.dx + finger.globalX, this.dy + finger.globalY); }
        })
        .onActionEnd(() => { this.onGrab(false); })
        .onActionCancel(() => { this.onGrab(false); }));
  }
}
