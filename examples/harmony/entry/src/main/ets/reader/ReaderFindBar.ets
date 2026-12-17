import { KeyCode } from '@kit.InputKit';

@Component
export struct ReaderFindBar {
  @Prop query: string = '';
  @Prop caption: string = '';
  @Prop hasMatches: boolean = false;
  @Prop dark: boolean = false;
  focusId: string = '';
  onEdit: (query: string) => void = () => {};
  onStep: (previous: boolean) => void = () => {};
  onClose: () => void = () => {};
  private composing: boolean = false;

  private handleFindKey(event: KeyEvent): boolean {
    if (event.type !== KeyType.Down) { return false; }
    const reverse = event.getModifierKeyState?.(['Shift']) === true;
    if (event.keyCode === KeyCode.KEYCODE_F3 ||
        (!this.composing && reverse && (event.keyCode === KeyCode.KEYCODE_ENTER ||
          event.keyCode === KeyCode.KEYCODE_NUMPAD_ENTER))) {
      this.onStep(reverse);
      return true;
    }
    if (event.keyCode === KeyCode.KEYCODE_ESCAPE && !this.composing) {
      this.onClose();
      return true;
    }
    return false;
  }

  build() {
    Row({ space: 6 }) {
      TextInput({ text: this.query, placeholder: '查找文档' })
        .layoutWeight(1).height(36).maxLength(128).enterKeyType(EnterKeyType.Search)
        .id(this.focusId)
        .onKeyPreIme((event: KeyEvent): boolean => this.handleFindKey(event))
        .onChange((text: string, preview?: PreviewText) => {
          this.composing = (preview?.value.length ?? 0) > 0;
          if (!this.composing) { this.onEdit(text); }
        })
        .onSubmit((_key: EnterKeyType, event: SubmitEvent) => {
          event.keepEditableState();
          this.onStep(false);
        });
      Text(this.caption).fontSize(12).fontColor(this.dark ? '#D6DCE5' : '#202529')
        .maxLines(1).accessibilityText(this.caption);
      Button('↑').width(34).height(34).padding(0).accessibilityText('上一项结果')
        .enabled(this.hasMatches).id('jade-find-previous').onClick(() => { this.onStep(true); });
      Button('↓').width(34).height(34).padding(0).accessibilityText('下一项结果')
        .enabled(this.hasMatches).id('jade-find-next').onClick(() => { this.onStep(false); });
    }.width('100%').padding({ left: 9, right: 9, top: 2, bottom: 5 })
      .backgroundColor(this.dark ? '#262B33' : '#EAF1EF');
  }
}
