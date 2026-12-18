import CJadeApple
import CoreGraphics
import Foundation

@MainActor
final class ReaderSession: JadeAXSource {
    private final class Handle {
        let native: OpaquePointer
        init(_ native: OpaquePointer) { self.native = native }
        deinit { jade_apple_destroy(native) }
    }
    private struct Node {
        let semantics: JadeAXSemantics
        let rect: CGRect
        let action: UInt8
    }

    private var handle: Handle?
    private(set) var generation: UInt64 = 0
    private(set) var membershipRevision: UInt64 = 0
    private var queriedRevision: UInt64?
    private var ids: [JadeAXID] = []
    private var nodes: [JadeAXID: Node] = [:]
    private var requestDraw: (() -> Void)?
    private var onAction: ((UInt8, String) -> Bool)?
    private var pending: (JadeAXID, @MainActor (Bool) -> Void)?
    private var presented = false
    private var rasterBuffer = Data()

    func bind(draw: @escaping () -> Void, action: @escaping (UInt8, String) -> Bool) {
        requestDraw = draw
        onAction = action
    }

    @discardableResult
    func open(_ markdown: String, root: URL?) -> Bool {
        // The C API uses C strings. Reject NUL rather than silently truncating.
        guard !markdown.utf8.contains(0) else { return false }
        let raw = markdown.withCString { md in
            guard let root, root.isFileURL else { return jade_apple_create(md, nil) }
            return root.path.withCString { jade_apple_create(md, $0) }
        }
        guard let raw else { return false }
        generation &+= 1
        handle = Handle(raw)
        presented = false
        clearSnapshot()
        let old = pending
        pending = nil
        old?.1(false)
        requestDraw?()
        return true
    }

    private func clearSnapshot() {
        queriedRevision = nil
        ids.removeAll(keepingCapacity: true)
        nodes.removeAll(keepingCapacity: true)
    }

    func releaseAccessibilitySnapshot() {
        let old = pending
        pending = nil
        clearSnapshot()
        membershipRevision &+= 1
        old?.1(false)
    }

    func raster(size: CGSize, scale: CGFloat) -> CGImage? {
        guard let handle, size.width > 0, size.height > 0, scale > 0,
              size.width.isFinite, size.height.isFinite, scale.isFinite else { return nil }
        let px = (size.width * scale).rounded(.up), py = (size.height * scale).rounded(.up)
        guard px <= 16_384, py <= 16_384, px * py <= 16_777_216 else { return nil }
        let width = Int(px), height = Int(py), stride = width * 4
        let count = stride * height
        if rasterBuffer.count != count { rasterBuffer = Data(count: count) }
        let ok = rasterBuffer.withUnsafeMutableBytes { bytes -> Bool in
            jade_apple_draw(handle.native, Float(size.width), Float(size.height), Float(scale),
                            Int32(width), Int32(height),
                            bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
        }
        guard ok, let provider = CGDataProvider(data: rasterBuffer as CFData) else { return nil }
        let alpha = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue)
        return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
                       bytesPerRow: stride, space: CGColorSpaceCreateDeviceRGB(),
                       bitmapInfo: [.byteOrder32Little, alpha], provider: provider,
                       decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }

    // Called after the platform host has drawn this viewport into its native context.
    // Never run any AX projection from paint unless a system focus reveal is pending.
    func didDraw() {
        membershipRevision &+= 1
        presented = true
        clearSnapshot()
        guard let (id, done) = pending else { return }
        pending = nil
        let revision = membershipRevision
        DispatchQueue.main.async { [weak self] in
            guard let self, self.membershipRevision == revision, self.generation == id.generation else {
                done(false); return
            }
            done(self.visibleRect(for: id) != nil)
        }
    }

    func scroll(_ dy: Float) {
        guard let handle, jade_apple_scroll(handle.native, dy) else { return }
        presented = false
        releaseAccessibilitySnapshot()
        requestDraw?()
    }

    func click(at point: CGPoint) -> Bool {
        guard let handle, presented else { return false }
        let action = ActionBox()
        let context = Unmanaged.passUnretained(action).toOpaque()
        guard jade_apple_click(handle.native, Float(point.x), Float(point.y), context, Self.receiveAction),
              let (kind, payload) = action.result else { return false }
        return onAction?(kind, payload) ?? false
    }

    func visibleIDs() -> [JadeAXID] { materialize(); return ids }
    func semantics(for id: JadeAXID) -> JadeAXSemantics? { materialize(); return nodes[id]?.semantics }
    func visibleRect(for id: JadeAXID) -> CGRect? { materialize(); return nodes[id]?.rect }

    func adjacent(to id: JadeAXID, direction: JadeAXDirection) -> JadeAXID? {
        guard let handle, id.generation == generation else { return nil }
        var result = JadeKey(block: 0, part: 0, fragment: 0)
        guard jade_apple_neighbour(handle.native, key(id), direction == .next, &result) else { return nil }
        return axID(result)
    }

    func reveal(_ id: JadeAXID, completion: @escaping @MainActor (Bool) -> Void) -> Bool {
        guard let handle, id.generation == generation, jade_apple_reveal(handle.native, key(id)) else { return false }
        presented = false
        releaseAccessibilitySnapshot()
        pending = (id, completion)
        requestDraw?()
        return true
    }

    func activate(_ id: JadeAXID) -> Bool {
        guard let handle, id.generation == generation, presented else { return false }
        materialize()
        guard let code = nodes[id]?.action, code != 0 else { return false }
        let action = ActionBox()
        let context = Unmanaged.passUnretained(action).toOpaque()
        guard jade_apple_activate(handle.native, key(id), code, context, Self.receiveAction),
              let (kind, payload) = action.result else { return false }
        return onAction?(kind, payload) ?? false
    }

    func focusChanged(_ id: JadeAXID?) {}

    private func axID(_ key: JadeKey) -> JadeAXID {
        JadeAXID(generation: generation, block: UInt64(truncatingIfNeeded: key.block),
                 part: UInt64(truncatingIfNeeded: key.part),
                 fragment: UInt64(truncatingIfNeeded: key.fragment))
    }

    private func key(_ id: JadeAXID) -> JadeKey {
        JadeKey(block: Int(truncatingIfNeeded: id.block), part: Int(truncatingIfNeeded: id.part),
                fragment: Int(truncatingIfNeeded: id.fragment))
    }

    private final class ActionBox { var result: (UInt8, String)? }
    private static let receiveAction: JadeActionSink = { raw, code, bytes, count in
        guard let raw, let bytes else { return false }
        let box = Unmanaged<ActionBox>.fromOpaque(raw).takeUnretainedValue()
        box.result = (code, String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self))
        return true
    }

    private final class SnapshotBox { var nodes: [(JadeKey, Node)] = [] }
    private static let receiveNode: JadeNodeSink = { raw, ptr in
        guard let raw, let wire = ptr?.pointee, let bytes = wire.label else { return false }
        let box = Unmanaged<SnapshotBox>.fromOpaque(raw).takeUnretainedValue()
        let sourceLabel = String(decoding: UnsafeBufferPointer(start: bytes, count: wire.label_len), as: UTF8.self)
        let label: String
        if wire.role == 7 && sourceLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            label = NSLocalizedString("Empty cell", bundle: .module, comment: "Read-only Markdown table cell")
        } else if wire.ordinal > 0 {
            label = String.localizedStringWithFormat(
                NSLocalizedString("%llu. %@", comment: "Ordered list item"), wire.ordinal, sourceLabel)
        } else {
            label = sourceLabel
        }
        let role: JadeAXRole
        switch wire.role {
        case 1: role = .heading
        case 2: role = .link
        case 3: role = .image
        case 4: role = .button
        case 5: role = .task
        case 6: role = .listItem
        default: role = .text
        }
        let checked = wire.checked >= 0 ? wire.checked != 0 : nil
        let value: String?
        if let checked {
            value = checked
                ? NSLocalizedString("Checked", bundle: .module, comment: "Read-only Markdown task")
                : NSLocalizedString("Unchecked", bundle: .module, comment: "Read-only Markdown task")
        } else if wire.role == 1 && wire.level > 0 {
            value = String.localizedStringWithFormat(
                NSLocalizedString("Heading level %d", comment: "Markdown heading level"), Int(wire.level))
        } else if wire.role == 7 {
            value = String.localizedStringWithFormat(
                NSLocalizedString("Row %u, column %u", bundle: .module, comment: "Markdown table coordinates"),
                wire.row &+ 1, wire.column &+ 1)
        } else {
            value = nil
        }
        box.nodes.append((wire.key, Node(
            semantics: JadeAXSemantics(role: role, label: label, hasAction: wire.action != 0,
                                       value: value, checked: checked),
            rect: CGRect(x: CGFloat(wire.left), y: CGFloat(wire.top),
                         width: CGFloat(wire.width), height: CGFloat(wire.height)),
            action: wire.action
        )))
        return true
    }

    private func materialize() {
        guard let handle, presented, queriedRevision != membershipRevision else { return }
        queriedRevision = membershipRevision
        let box = SnapshotBox()
        jade_apple_snapshot(handle.native, Unmanaged.passUnretained(box).toOpaque(), Self.receiveNode)
        for (key, node) in box.nodes {
            let id = axID(key)
            if nodes.updateValue(node, forKey: id) == nil { ids.append(id) }
        }
    }
}

func paintJadeRaster(_ image: CGImage, into context: CGContext, bounds: CGRect) {
    context.saveGState()
    context.translateBy(x: bounds.minX, y: bounds.maxY)
    context.scaleBy(x: 1, y: -1)
    context.interpolationQuality = .none
    context.draw(image, in: CGRect(origin: .zero, size: bounds.size))
    context.restoreGState()
}
