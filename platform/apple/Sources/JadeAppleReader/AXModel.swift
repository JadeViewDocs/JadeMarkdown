import Foundation

// Shared by UIKit/AppKit; mirror Rust's stable source IDs within a document.
struct JadeAXID: Hashable {
    let generation: UInt64
    let block: UInt64
    let part: UInt64
    let fragment: UInt64
}

enum JadeAXRole { case text, heading, image, link, button, task, listItem }
enum JadeAXDirection: Equatable { case previous, next }

struct JadeAXSemantics {
    let role: JadeAXRole
    let label: String  // For images this is the Markdown alt, not OCR or URL.
    let hasAction: Bool
    let value: String?
    let checked: Bool?
}

// Implement at the actual reader integration boundary, never in the draw loop.
@MainActor protocol JadeAXSource: AnyObject {
    var generation: UInt64 { get }
    // Changes only when the ordered window of exposed IDs changes.
    var membershipRevision: UInt64 { get }
    func visibleIDs() -> [JadeAXID]
    func semantics(for id: JadeAXID) -> JadeAXSemantics?
    // Already intersected with the committed viewport. Convert px to points
    // and translate Y if needed here, not in the platform AX implementations.
    func visibleRect(for id: JadeAXID) -> CGRect?
    func adjacent(to id: JadeAXID, direction: JadeAXDirection) -> JadeAXID?
    func reveal(_ id: JadeAXID, completion: @escaping @MainActor (Bool) -> Void) -> Bool
    func activate(_ id: JadeAXID) -> Bool
    func focusChanged(_ id: JadeAXID?)
}

@MainActor final class JadeAXWindow {
    weak var source: (any JadeAXSource)?
    private var generation: UInt64?
    private var membershipRevision: UInt64?
    private var visible: [JadeAXID] = []
    private(set) var focus: JadeAXID?
    private var serial: UInt64 = 0

    func reset(to source: (any JadeAXSource)?) {
        self.source = source
        generation = nil
        membershipRevision = nil
        visible.removeAll()
        focus = nil
        serial &+= 1
    }

    func ids() -> [JadeAXID] {
        guard let source else { return [] }
        if generation != source.generation {
            generation = source.generation
            membershipRevision = nil
            focus = nil
            serial &+= 1
        }
        if membershipRevision != source.membershipRevision {
            membershipRevision = source.membershipRevision
            // Rust must bound the window and omit decorative (empty-alt)
            // images before this call. Do not scan the entire document here.
            visible = source.visibleIDs().filter { $0.generation == source.generation }
        }
        return visible
    }

    func focusDidChange(_ id: JadeAXID?, clearing previous: JadeAXID? = nil) {
        guard let source else { return }
        if let previous, focus != previous { return }
        guard id == nil || id?.generation == source.generation else { return }
        guard id != focus else { return }
        serial &+= 1
        focus = id
        source.focusChanged(id)
    }

    func page(
        _ direction: JadeAXDirection, complete: @escaping @MainActor (JadeAXID) -> Void
    ) -> Bool {
        let ids = ids()
        guard let source,
              let edge = direction == .next ? ids.last : ids.first,
              let target = source.adjacent(to: edge, direction: direction),
              target.generation == source.generation else { return false }
        serial &+= 1
        let request = serial
        return source.reveal(target) { [weak self] shown in
            guard let self, shown, self.serial == request,
                  self.source?.generation == target.generation,
                  self.ids().contains(target) else { return }
            complete(target)
        }
    }
}
