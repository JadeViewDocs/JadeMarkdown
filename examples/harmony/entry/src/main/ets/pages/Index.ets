import { common } from '@kit.AbilityKit';
import { fileIo, picker } from '@kit.CoreFileKit';
import { JadeMarkdownController, JadeMarkdownReader } from '../reader/JadeMarkdownReader';
import { previewBundledImage } from '../reader/PreviewImage';

const MAX_SOURCE = 16 * 1024 * 1024;

@Entry
@Component
struct Index {
  @State private status: string = '';
  @State private dark: boolean = false;
  @State private busy: boolean = true;
  @State private compact: boolean = true;
  @State private active: boolean = false;
  @State private title: string = 'JadeMarkdown';
  @State private findOpen: boolean = false;

  private readonly reader: JadeMarkdownController = new JadeMarkdownController();
  private readGeneration: number = 0;
  private bundled: boolean = false;
  private previewing: boolean = false;

  aboutToAppear(): void { this.load(); }
  aboutToDisappear(): void { this.readGeneration += 1; }
  onPageShow(): void { this.active = true; }
  onPageHide(): void { this.active = false; }

  private host(): common.UIAbilityContext {
    return this.getUIContext().getHostContext() as common.UIAbilityContext;
  }

  private async openLink(url: string): Promise<void> {
    if (!/^https?:\/\/[^ \r\n]+$/i.test(url)) { return; }
    try {
      await this.host().startAbility({
        action: 'ohos.want.action.viewData', entities: ['entity.system.browsable'], uri: url
      });
    } catch (_error) { this.status = '系统未能打开链接。'; }
  }

  private async openImage(source: string): Promise<void> {
    if (!this.bundled || source !== 'jade-preview.png' || this.previewing) { return; }
    this.previewing = true;
    try { await previewBundledImage(this.host()); }
    catch (_error) { this.status = '系统图片预览未能打开。'; }
    finally { this.previewing = false; }
  }

  private async pick(): Promise<void> {
    try {
      const options = new picker.DocumentSelectOptions();
      options.maxSelectNumber = 1;
      const selected = await new picker.DocumentViewPicker(this.host()).select(options);
      if (selected.length > 0) {
        const uri = selected[0];
        const path = uri.substring(uri.lastIndexOf('/') + 1);
        let label = path;
        try { label = decodeURIComponent(path); } catch (_error) { }
        this.load(uri, label);
      }
    } catch (_error) {
      this.status = '无法打开文件选择器。';
    }
  }

  private async localBytes(uri: string): Promise<Uint8Array> {
    const file = await fileIo.open(uri, fileIo.OpenMode.READ_ONLY);
    try {
      const stat = await fileIo.stat(file.fd);
      if (stat.size > MAX_SOURCE || stat.size < 0) { throw new Error('最大支持 16 MiB 的 UTF-8 Markdown。'); }
      const bytes = new ArrayBuffer(stat.size + 1);
      const length = await fileIo.read(file.fd, bytes);
      if (length !== stat.size) { throw new Error('读取过程中文件已变化，请重新打开。'); }
      return new Uint8Array(bytes, 0, length);
    } finally {
      await fileIo.close(file);
    }
  }

  private async load(uri?: string, title: string = 'JadeMarkdown'): Promise<void> {
    this.readGeneration += 1;
    const request = this.readGeneration;
    this.busy = true;
    this.status = '';
    try {
      const bytes = uri === undefined ? await this.host().resourceManager.getRawFileContent('preview.md') :
        await this.localBytes(uri);
      if (request === this.readGeneration) {
        this.bundled = uri === undefined;
        this.reader.open(bytes, this.bundled);
        this.title = title;
      }
    } catch (error) {
      if (request === this.readGeneration) {
        this.busy = false;
        this.status = error instanceof Error ? error.message : '无法读取 Markdown。';
      }
    }
  }


  build() {
    Column() {
      Row({ space: 6 }) {
        if (!this.compact) {
          Text(this.title).fontSize(15).fontWeight(FontWeight.Medium).maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis }).layoutWeight(1)
            .fontColor(this.dark ? '#D6DCE5' : '#202529');
        }
        Button('打开').type(ButtonType.Normal).height(34).onClick(() => { this.pick(); });
        Button('示例').type(ButtonType.Normal).height(34).onClick(() => { this.load(); });
        Button(this.dark ? '浅色' : '深色').type(ButtonType.Normal).height(34).onClick(() => {
          this.dark = !this.dark;
        });
        Button(this.findOpen ? '关闭查找' : '查找').type(ButtonType.Normal).height(34).enabled(!this.busy)
          .id('jade-find').onClick(() => { this.reader.toggleFind(); });
        if (this.busy) { LoadingProgress().width(18).height(18); }
      }.width('100%').padding({ left: 9, right: 9, top: 5, bottom: 5 })
        .backgroundColor(this.dark ? '#262B33' : '#EAF1EF');

      if (this.status.length > 0) {
        Text(this.status).fontSize(12).fontColor(this.dark ? '#D6DCE5' : '#202529')
          .width('100%').maxLines(2).padding({ left: 12, right: 12, top: 3, bottom: 3 });
      }
      JadeMarkdownReader({ controller: this.reader, dark: this.dark, active: this.active,
        onReady: (): void => { this.busy = false; },
        onError: (message: string): void => { this.status = message; this.busy = false; },
        onViewport: (width: number): void => { this.compact = width < 520; },
        onFindVisibilityChange: (open: boolean): void => { this.findOpen = open; },
        experimentalNativeAccessibility: AppStorage.get<boolean>('jadeNativeAccessibilityQa') === true,
        onLinkClick: (url: string): void => { this.openLink(url); },
        onImageClick: (source: string): void => { this.openImage(source); }
      }).width('100%').layoutWeight(1);
    }.width('100%').height('100%').backgroundColor(this.dark ? '#1D2025' : '#FAFAFC');
  }
}
