addToLibrary({
  $jade_emoji: {
    canvas: null,
    utf8: null,
    font: function(size) {
      return size + 'px "Segoe UI Emoji", "Apple Color Emoji", "Noto Color Emoji", emoji, sans-serif';
    },
    get: function() {
      this.utf8 ??= new TextDecoder();
      this.canvas ??= new OffscreenCanvas(2, 2);
      return this.canvas.getContext('2d', {willReadFrequently:true});
    },
  },
  jade_host_emoji_metrics__deps: ['$jade_emoji'],
  jade_host_emoji_metrics(ptr, len, size, out) {
    try {
      var ctx = jade_emoji.get();
      ctx.font = jade_emoji.font(size);
      ctx.direction = 'ltr';
      ctx.textAlign = 'left';
      ctx.textBaseline = 'alphabetic';
      var text = jade_emoji.utf8.decode(HEAPU8.subarray(ptr,ptr+len));
      var m = ctx.measureText(text);
      HEAPF32.set([m.width,m.actualBoundingBoxLeft,m.actualBoundingBoxRight,
        m.actualBoundingBoxAscent,m.actualBoundingBoxDescent], out >> 2);
      return 1;
    } catch { return 0; }
  },
  jade_host_emoji_tile__deps: ['$jade_emoji'],
  jade_host_emoji_tile(ptr,len,size,scale,x,y,w,h,out) {
    try {
      var ctx = jade_emoji.get();
      if (ctx.canvas.width !== w || ctx.canvas.height !== h) {
        ctx.canvas.width = w;
        ctx.canvas.height = h;
      } else {
        ctx.clearRect(0,0,w,h);
      }
      ctx.font = jade_emoji.font(size*scale);
      ctx.direction = 'ltr';
      ctx.textAlign = 'left';
      ctx.textBaseline = 'alphabetic';
      ctx.fillText(jade_emoji.utf8.decode(HEAPU8.subarray(ptr,ptr+len)),x,y);
      HEAPU8.set(ctx.getImageData(0,0,w,h).data,out);
      return 1;
    } catch { return 0; }
  },
});
