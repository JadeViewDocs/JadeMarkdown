export type ToolbarMode = 'source' | 'preview' | 'visual' | 'split';
export type ToolbarFormat = 'heading' | 'bold' | 'italic' | 'link' | 'quote' | 'bullet' | 'ordered' | 'code';
export type ToolbarHistory = 'undo' | 'redo';
export type BuiltinToolbarId = ToolbarMode | ToolbarFormat | ToolbarHistory | 'readOnly';
export type ToolbarIcon = BuiltinToolbarId | 'unlocked' | ((document: Document) => SVGSVGElement);
export interface CustomToolbarItem {
  readonly id: string;
  readonly label: string;
  readonly text?: string;
  readonly tooltip?: string;
  readonly shortcut?: string;
  readonly icon?: ToolbarIcon;
}
export type ToolbarItem = BuiltinToolbarId | CustomToolbarItem;
export type ToolbarAction =
  | { type: 'format'; id: ToolbarFormat; value?: undefined }
  | { type: 'history'; id: ToolbarHistory; value?: undefined }
  | { type: 'view'; id: ToolbarMode; value?: undefined }
  | { type: 'lock'; id: 'readOnly'; value: boolean }
  | { type: 'custom'; id: string; value?: undefined };
export interface ToolbarState {
  ready?: boolean;
  mode?: ToolbarMode;
  readOnly?: boolean;
  canUndo?: boolean;
  canRedo?: boolean;
  formats?: readonly ToolbarFormat[] | null;
  custom?: ReadonlyMap<string, { enabled?: boolean; pressed?: boolean }>;
}
export interface Toolbar {
  setItems(items: readonly ToolbarItem[]): void;
  setState(update: ToolbarState): void;
  dispose(): void;
}
export const DEFAULT_TOOLBAR: readonly BuiltinToolbarId[];
export function mountToolbar(
  root: HTMLElement,
  options?: {
    items?: readonly ToolbarItem[];
    label?: string;
    onAction?: (action: ToolbarAction) => void;
  },
): Toolbar;
