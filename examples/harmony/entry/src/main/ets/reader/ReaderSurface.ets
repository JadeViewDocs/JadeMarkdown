import { UIContext } from '@kit.ArkUI';
import bridge from 'libjademarkdown.so';
import { SelectionFrame } from './SelectionChrome';

// A surface ID names the platform buffer queue, not a desktop window. Hardware
// folds/rehosting may replace this ID while the Rust document remains alive.
export class ReaderSurface extends XComponentController {
  private session?: object;
  private ui?: UIContext;
  private surfaceId: string = '0';
  private surfaceW: number = 0;
  private surfaceH: number = 0;
  private areaW: number = 0;
  private areaH: number = 0;
  private widthSent: number = 0;
  private heightSent: number = 0;
  private densitySent: number = 0;
  private fontScaleSent: number = 0;
  bind(session: object, ui: UIContext): void {
    this.session = session;
    this.ui = ui;
    if (this.surfaceId !== '0') { bridge.surface(session, this.surfaceId); }
    this.metrics();
  }

  unbind(): void {
    this.session = undefined;
    this.ui = undefined;
  }

  onSurfaceCreated(id: string): void {
    this.surfaceId = id;
    this.surfaceW = 0;
    this.surfaceH = 0;
    if (this.session) { bridge.surface(this.session, id); }
    this.metrics();
  }

  onSurfaceChanged(id: string, rect: SurfaceRect): void {
    if (id !== this.surfaceId) { return; }
    this.surfaceW = rect.surfaceWidth;
    this.surfaceH = rect.surfaceHeight;
    this.metrics();
  }

  onSurfaceDestroyed(id: string): void {
    if (id !== this.surfaceId) { return; }
    this.surfaceId = '0';
    this.surfaceW = 0;
    this.surfaceH = 0;
    if (this.session) {
      bridge.surface(this.session, '0');
    }
  }

  onArea(widthVp: number, heightVp: number): void {
    this.areaW = widthVp;
    this.areaH = heightVp;
    this.metrics();
  }

  pixels(value: number): number { return this.ui?.vp2px(value) ?? value; }

  selectionFrame(raw: string): SelectionFrame | undefined {
    return SelectionFrame.read(raw, this.widthSent, this.heightSent, this.densitySent);
  }

  metrics(): void {
    const session = this.session;
    const ui = this.ui;
    if (!session || !ui || this.surfaceId === '0') { return; }
    const density = ui.vp2px(1);
    if (!Number.isFinite(density) || density <= 0) { return; }
    const font = ui.fp2px(1) / density;
    // The real surface size is authoritative. Area callbacks bootstrap the first
    // frame and account for density; never impose a fixed size or aspect ratio.
    const width = Math.max(0, Math.min(8192, Math.round(this.surfaceW || ui.vp2px(this.areaW))));
    const height = Math.max(0, Math.min(8192, Math.round(this.surfaceH || ui.vp2px(this.areaH))));
    if (width === this.widthSent && height === this.heightSent &&
        density === this.densitySent && font === this.fontScaleSent) { return; }
    this.widthSent = width;
    this.heightSent = height;
    this.densitySent = density;
    this.fontScaleSent = font;
    bridge.size(session, width, height, density, font);
  }
}
