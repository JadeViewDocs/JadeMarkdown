#if canImport(AppKit)
import AppKit

/// Example native surface using JadeMarkdown's existing Skia renderer.
@MainActor public final class JadeReaderView: JadeAccessibleSurfaceView {
    private let reader = ReaderSession()
    public var onOpenLink: ((String) -> Bool)?
    public var onOpenImage: ((String) -> Bool)?

    public override init(frame: CGRect) { super.init(frame: frame); configure() }
    public required init?(coder: NSCoder) { super.init(coder: coder); configure() }
    public override var isFlipped: Bool { true }
    public override var acceptsFirstResponder: Bool { true }

    private func configure() {
        setDocumentAccessibilitySource(reader)
        reader.bind(draw: { [weak self] in self?.needsDisplay = true }, action: { [weak self] kind, text in
            switch kind {
            case 1: return self?.onOpenLink?(text) ?? false
            case 2:
                NSPasteboard.general.clearContents()
                return NSPasteboard.general.setString(text, forType: .string)
            case 3: return self?.onOpenImage?(text) ?? false
            default: return false
            }
        })
    }

    @discardableResult public func open(_ markdown: String, resourceRoot: URL? = nil) -> Bool {
        reader.open(markdown, root: resourceRoot)
    }
    public override func draw(_ dirtyRect: NSRect) {
        guard let context = NSGraphicsContext.current?.cgContext,
              let image = reader.raster(size: bounds.size, scale: window?.backingScaleFactor ?? 1) else { return }
        paintJadeRaster(image, into: context, bounds: bounds)
        reader.didDraw()
    }
    public override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        needsDisplay = true
    }
    public override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        needsDisplay = true
    }
    public override func scrollWheel(with event: NSEvent) { reader.scroll(-Float(event.scrollingDeltaY)) }
    public override func mouseUp(with event: NSEvent) { _ = reader.click(at: convert(event.locationInWindow, from: nil)) }
}
#endif
