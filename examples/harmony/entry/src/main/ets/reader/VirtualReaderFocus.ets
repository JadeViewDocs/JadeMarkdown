import { accessibility } from '@kit.AccessibilityKit';
import { FrameCallback, UIContext } from '@kit.ArkUI';

class AfterVirtualLayout extends FrameCallback {
  private readonly run: () => void;

  constructor(run: () => void) {
    super();
    this.run = run;
  }

  onIdle(_remainingNanos: number): void { this.run(); }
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
