export interface EditorState {
  source: string;
  revision: number;
  selectionStart: number;
  selectionEnd: number;
  selectionDirection: 'forward' | 'backward';
  canUndo: boolean;
  canRedo: boolean;
  dirty: boolean;
}
export interface OutlineHeading { block: number; level: number; text: string; sourceStart: number | null; }
export type MarkdownCommand = 'bold' | 'italic' | 'heading' | 'quote' | 'bullet' | 'ordered' | 'link' | 'code';
export interface WebEditor {
  format(command: MarkdownCommand): boolean;
  undo(): boolean;
  redo(): boolean;
  getSource(): string;
  getState(): EditorState;
  getOutline(): OutlineHeading[];
  getPreviewTarget(block: number, revision: number): HTMLElement | null;
  dispose(): void;
}
export function createEditor(markdown?: string, options?: { allowHtml?: boolean }): Promise<import('./pkg/jade_markdown_web.js').BrowserEditor>;
export function mountEditor(options: {
  source: HTMLTextAreaElement;
  preview?: HTMLElement;
  markdown?: string;
  allowHtml?: boolean;
  imageUrl?: (source: string) => string | undefined;
  onUpdate?: (result: { state: EditorState; outline: OutlineHeading[] }) => void;
  onError?: (error: unknown) => void;
}): Promise<WebEditor>;
