import bridge from 'libjademarkdown.so';
import { ReaderSurface } from './ReaderSurface';

// Platform gestures and native coordinates only. Rust owns the document,
// hit testing and selection; the ArkUI shell owns focus and overlays.
export class HarmonyReaderInput {
  private session?: object;
  private areaW: number = 0;
  private areaH: number = 0;
  private lastPanX: number = 0;
  private lastPanY: number = 0;
  private mouseDown: boolean = false;
  private mouseLeftSurface: boolean = false;
  private mousePressX: number = 0;
  private mousePressY: number = 0;
  private mousePressTime: number = -1;
  private mouseMoved: boolean = false;
  private lastClickX: number = 0;
  private lastClickY: number = 0;
  private lastClickTime: number = -1;

  private readonly rendererSurface: ReaderSurface;

  constructor(rendererSurface: ReaderSurface) { this.rendererSurface = rendererSurface; }

  bind(session: object): void { this.session = session; }
  unbind(): void { this.session = undefined; }

  setArea(width: number, height: number): void {
    this.areaW = width;
    this.areaH = height;
  }

  touch(event: TouchEvent): void {
    if (event.source === SourceType.Mouse) { return; }
    if (event.type === TouchType.Cancel) { this.pointer(5); return; }
    const finger = event.changedTouches[0];
    if (!finger) { return; }
    if (event.type === TouchType.Down) { this.pointer(9, finger.x, finger.y); }
    else if (event.type === TouchType.Move) { this.pointer(10, finger.x, finger.y); }
    else if (event.type === TouchType.Up) { this.pointer(11, finger.x, finger.y); }
  }

  wheel(x: number, y: number): void {
    if (this.session && (x !== 0 || y !== 0)) {
      this.lastClickTime = -1;
      if (this.mouseDown) { this.mouseMoved = true; }
      bridge.wheel(this.session, this.rendererSurface.pixels(x), this.rendererSurface.pixels(y));
    }
  }

  pointer(kind: number, x: number = 0, y: number = 0): void {
    if (this.session) {
      bridge.pointer(this.session, kind, this.rendererSurface.pixels(x), this.rendererSurface.pixels(y));
    }
  }

  private nearMousePoint(x: number, y: number, x0: number, y0: number): boolean {
    const dx = x - x0;
    const dy = y - y0;
    return dx * dx + dy * dy <= 25;
  }

  cancelMouse(): void {
    this.mouseDown = false;
    this.mouseLeftSurface = false;
    this.lastClickTime = -1;
    this.pointer(5);
  }

  mouse(event: MouseEvent, focusDocument: () => void): void {
    // ArkUI x/y are already local to the XComponent in vp, including floating windows.
    const left = event.button === MouseButton.Left;
    const action = event.action === MouseAction.Move ? 0 :
      left && event.action === MouseAction.Press ? 1 :
      left && event.action === MouseAction.Release ? 2 : -1;
    this.mouseSample(action, event.x, event.y, event.timestamp, focusDocument,
      event.pressedButtons?.includes(MouseButton.Left));
  }

  nativeMouse(raw: string, focusDocument: () => void): void {
    try {
      const values = JSON.parse(raw) as number[];
      if (values.length !== 4) { return; }
      if (values[0] === 3) { this.cancelMouse(); }
      else if (values[0] === 4) { this.hover(false); }
      else { this.mouseSample(values[0], values[1], values[2], values[3], focusDocument); }
    } catch (_error) { /* Ignore an incomplete platform sample. */ }
  }

  private mouseSample(action: number, x: number, y: number, timestamp: number,
    focusDocument: () => void, pressedLeft?: boolean): void {
    if (action === 1) {
      focusDocument();
      this.mouseDown = true;
      this.mouseLeftSurface = false;
      this.mousePressX = x;
      this.mousePressY = y;
      this.mousePressTime = timestamp;
      this.mouseMoved = false;
      this.pointer(1, x, y);
    } else if (action === 2) {
      const duration = timestamp - this.mousePressTime;
      const click = this.mouseDown && !this.mouseMoved && duration >= 0 && duration <= 400000000 &&
        this.nearMousePoint(x, y, this.mousePressX, this.mousePressY);
      this.mouseDown = false;
      this.mouseLeftSurface = false;
      this.pointer(2, x, y);
      // ArkUI event timestamps use nanoseconds; use viewport units for travel.
      const interval = timestamp - this.lastClickTime;
      if (click && this.lastClickTime >= 0 && interval > 0 && interval <= 500000000 &&
        this.nearMousePoint(x, y, this.lastClickX, this.lastClickY)) {
        this.lastClickTime = -1;
        this.pointer(14, x, y);
      } else {
        this.lastClickTime = click ? timestamp : -1;
        this.lastClickX = x;
        this.lastClickY = y;
      }
    } else if (action === 0) {
      // Wheel-adjacent moves can omit Left. Recover a missed release only
      // after leaving the reader, not during a drag inside the document.
      if (this.mouseDown && this.mouseLeftSurface && x >= 0 && x < this.areaW &&
        y >= 0 && y < this.areaH) {
        if (pressedLeft === false) {
          this.cancelMouse();
        } else {
          this.mouseLeftSurface = false;
        }
      }
      if (this.mouseDown && !this.nearMousePoint(x, y, this.mousePressX, this.mousePressY)) {
        this.mouseMoved = true;
      }
      this.pointer(0, x, y);
    }
  }

  pan(event: GestureEvent): void {
    if (event.source === SourceType.Mouse) { return; }
    const dx = this.lastPanX - event.offsetX;
    const dy = this.lastPanY - event.offsetY;
    this.lastPanX = event.offsetX;
    this.lastPanY = event.offsetY;
    if (Math.abs(dx) > Math.abs(dy)) { this.wheel(dx, 0); }
    else { this.wheel(0, dy); }
  }

  hover(hovered: boolean): void {
    if (!hovered) {
      if (this.mouseDown) { this.mouseLeftSurface = true; }
      else { this.pointer(5); }
    }
  }

  click(event: ClickEvent): void {
    if (event.source !== SourceType.Mouse) { this.pointer(3, event.x, event.y); }
  }

  startPan(event: GestureEvent): void {
    // A touch pan cancels touch press, never the left-button drag.
    if (event.source !== SourceType.Mouse) {
      this.lastPanX = 0;
      this.lastPanY = 0;
      this.pointer(5);
    }
  }

  longPress(event: GestureEvent): void {
    const finger = event.fingerList[0];
    if (finger && event.source !== SourceType.Mouse) { this.pointer(4, finger.localX, finger.localY); }
  }
}
