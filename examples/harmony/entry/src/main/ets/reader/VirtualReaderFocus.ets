import { accessibility } from '@kit.AccessibilityKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { FrameCallback, UIContext } from '@kit.ArkUI';

class AfterVirtualLayout extends FrameCallback {
  private readonly run: () => void;

  constructor(run: () => void) {
    super();
    this.run = run;
  }

  onIdle(_remainingNanos: number): void { this.run(); }
}

// Send the system scroll notification after the committed virtual viewport is laid out.
export function scrollAfterVirtualLayout(context: UIContext, stillCurrent: () => boolean): void {
  const bundleName: string = context.getHostContext()?.applicationInfo.name ?? '';
  if (!bundleName) { return; }
  context.postFrameCallback(new AfterVirtualLayout((): void => {
    if (!stillCurrent()) { return; }
    const event: accessibility.EventInfo = { type: 'scroll', bundleName: bundleName, triggerAction: 'common' };
    accessibility.sendAccessibilityEvent(event).then((): void => {
      hilog.debug(0x0000, 'JadeMarkdownA11y', 'System accepted reader scroll event.');
    }).catch((): void => {
      hilog.debug(0x0000, 'JadeMarkdownA11y', 'System rejected reader scroll event.');
    });
  }));
}

// The Rust surface has presented and the next ArkUI layout has completed.
// Request system focus on the virtual element, not keyboard focus on the canvas.
export function focusAfterVirtualLayout(context: UIContext, id: string, stillCurrent: () => boolean): void {
  const bundleName: string = context.getHostContext()?.applicationInfo.name ?? '';
  if (!bundleName) { stillCurrent(); return; }
  context.postFrameCallback(new AfterVirtualLayout((): void => {
    if (!stillCurrent()) { return; }
    const event: accessibility.EventInfo = {
      type: 'requestFocusForAccessibility',
      bundleName: bundleName,
      triggerAction: 'common',
      customId: id
    };
    accessibility.sendAccessibilityEvent(event).catch((): void => {
      // The system can reject a virtual target destroyed during window teardown.
    });
  }));
}
