export const create: (event: (kind: number, text: string) => void) => object;
export const close: (reader: object) => void;
export const document: (reader: object, bytes: Uint8Array, bundled: boolean) => void;
export const surface: (reader: object, surfaceId: string) => void;
export const size: (reader: object, width: number, height: number, density: number, fontScale: number) => void;
export const visible: (reader: object, show: boolean) => void;
export const theme: (reader: object, dark: boolean) => void;
export const wheel: (reader: object, dx: number, dy: number) => void;
export const pointer: (reader: object, action: number, x: number, y: number) => void;
export const find: (reader: object, id: number, query: string) => void;
export const findStep: (reader: object, id: number, direction: number) => void;
export const searchColors: (reader: object, ordinary: number, active: number) => void;
export const nativeScrollComplete: (session: object) => void;
export const nativeAccessibilityHost: (session: object, id: string, node: object | undefined, density: number, font: number, x: number, y: number) => string | undefined;
export const virtualAccessibility: (reader: object, enabled: boolean) => string;
export const virtualAccessibilityAction: (reader: object, document: string, lease: string, block: string,
  part: string, fragment: string, action: number) => void;
export const virtualAccessibilityReveal: (reader: object, document: string, lease: string, block: string,
  part: string, fragment: string, forward: boolean, sequence: string) => boolean;
export const virtualAccessibilityCancel: (reader: object, document: string, lease: string, sequence: string) => void;
