#if canImport(UIKit)
import UIKit

/// Example native surface using JadeMarkdown's existing Skia renderer.
@MainActor public final class JadeReaderView: JadeAccessibleSurfaceView {
    private let reader = ReaderSession()
    /// A link is delivered only after explicit activation.
    public var onOpenLink: ((String) -> Bool)?
    public var onOpenImage: ((String) -> Bool)?

    public override init(frame: CGRect) { super.init(frame: frame); configure() }
    public required init?(coder: NSCoder) { super.init(coder: coder); configure() }

    private func configure() {
        isOpaque = true
        contentMode = .redraw
        setDocumentAccessibilitySource(reader)
        reader.bind(draw: { [weak self] in self?.setNeedsDisplay() }, action: { [weak self] kind, text in
            switch kind {
            case 1: return self?.onOpenLink?(text) ?? false
            case 2: UIPasteboard.general.string = text; return true
            case 3: return self?.onOpenImage?(text) ?? false
            default: return false
            }
        })
        let pan = UIPanGestureRecognizer(target: self, action: #selector(pan(_:)))
        let tap = UITapGestureRecognizer(target: self, action: #selector(tap(_:)))
        tap.require(toFail: pan)
        addGestureRecognizer(pan)
        addGestureRecognizer(tap)
        NotificationCenter.default.addObserver(self, selector: #selector(voiceOverChanged),
            name: UIAccessibility.voiceOverStatusDidChangeNotification, object: nil)
    }

    @discardableResult public func open(_ markdown: String, resourceRoot: URL? = nil) -> Bool {
        reader.open(markdown, root: resourceRoot)
    }
    public override func draw(_ rect: CGRect) {
        guard let context = UIGraphicsGetCurrentContext(),
              let image = reader.raster(size: bounds.size, scale: contentScaleFactor) else { return }
        paintJadeRaster(image, into: context, bounds: bounds)
        reader.didDraw()
    }
    @objc private func voiceOverChanged() {
        if !UIAccessibility.isVoiceOverRunning { reader.releaseAccessibilitySnapshot() }
    }
    @objc private func pan(_ gesture: UIPanGestureRecognizer) {
        guard gesture.state == .changed else { return }
        reader.scroll(-Float(gesture.translation(in: self).y))
        gesture.setTranslation(.zero, in: self)
    }
    @objc private func tap(_ gesture: UITapGestureRecognizer) { _ = reader.click(at: gesture.location(in: self)) }
}
#endif
