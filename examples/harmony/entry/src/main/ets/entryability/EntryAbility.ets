import { Configuration, UIAbility, Want } from '@kit.AbilityKit';
import { window } from '@kit.ArkUI';

export default class EntryAbility extends UIAbility {
  private window?: window.Window;
  private metricEpoch: number = 0;
  private readonly onWindowSize = (_size: window.Size): void => this.noteMetrics();

  onCreate(want: Want): void {
    this.noteProbe(want);
    AppStorage.setOrCreate('jadeNativeAccessibilityQa',
      this.context.applicationInfo.debug && want.parameters?.['jadeNativeAccessibilityQa'] === true);
  }

  onNewWant(want: Want): void { this.noteProbe(want); }

  private noteProbe(want: Want): void {
    AppStorage.setOrCreate('jadeClipboardProbe',
      this.context.applicationInfo.debug && want.parameters?.['jadeClipboardProbe'] === true);
  }

  onWindowStageCreate(stage: window.WindowStage): void {
    const main = stage.getMainWindowSync();
    this.window = main;
    main.on('windowSizeChange', this.onWindowSize);
    stage.loadContent('pages/Index');
  }

  onConfigurationUpdate(_config: Configuration): void {
    this.noteMetrics();
  }

  onWindowStageDestroy(): void {
    this.window?.off('windowSizeChange', this.onWindowSize);
    this.window = undefined;
  }

  private noteMetrics(): void {
    // Some window events duplicate or precede the ArkUI area update. The reader
    // deduplicates again using actual component size, pixel density and font scale.
    this.metricEpoch += 1;
    AppStorage.setOrCreate('jadeMarkdownMetrics', this.metricEpoch);
  }
}
