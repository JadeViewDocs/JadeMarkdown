import { fileIo, fileUri } from '@kit.CoreFileKit';
import { filePreview } from '@kit.PreviewKit';
import { common } from '@kit.AbilityKit';

// The demo grants Preview Kit access only to its own verified bundled image.
// A destination from a local Markdown file or URL is never a filesystem grant.
export async function previewBundledImage(context: common.UIAbilityContext): Promise<void> {
  const name = 'jade-preview.png';
  const bytes = await context.resourceManager.getRawFileContent(name);
  const path = context.filesDir + '/jademarkdown-bundled-preview.png';
  const file = await fileIo.open(path, fileIo.OpenMode.CREATE | fileIo.OpenMode.WRITE_ONLY | fileIo.OpenMode.TRUNC);
  try {
    const data = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
    if (await fileIo.write(file.fd, data) !== bytes.byteLength) {
      throw new Error('预览文件写入不完整。');
    }
  } finally {
    await fileIo.close(file);
  }
  const uri = fileUri.getUriFromPath(path);
  if (!(await filePreview.canPreview(context, uri))) {
    throw new Error('系统无法预览这张图片。');
  }
  await filePreview.openPreview(context, { uri: uri, mimeType: 'image/png', title: name });
}
