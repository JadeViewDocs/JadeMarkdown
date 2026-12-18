#if canImport(UIKit)
import UIKit

@MainActor
private final class JadeUIKitAXElement: UIAccessibilityElement {
    let id: JadeAXID
    weak var host: JadeAccessibleSurfaceView?

    init(id: JadeAXID, host: JadeAccessibleSurfaceView) {
        self.id = id
        self.host = host
        super.init(accessibilityContainer: host)
    }

    override var accessibilityFrameInContainerSpace: CGRect {
        get { host?.rectangle(id) ?? .zero }
        set {}
    }

    override func accessibilityElementDidBecomeFocused() {
        host?.focusChanged(id)
    }

    override func accessibilityElementDidLoseFocus() {
        host?.focusChanged(nil, clearing: id)
    }

    override func accessibilityActivate() -> Bool {
        host?.activate(id) ?? false
    }
}

@MainActor
public class JadeAccessibleSurfaceView: UIView {
    private let model = JadeAXWindow()
    private var objects: [JadeAXID: JadeUIKitAXElement] = [:]
    private var objectIDs: [JadeAXID] = []
    // Bind once for each reader host; the host owns the source.
    func setDocumentAccessibilitySource(_ source: (any JadeAXSource)?) {
        model.reset(to: source)
        objects.removeAll()
        objectIDs.removeAll()
        isAccessibilityElement = false
    }

    public override func accessibilityElementCount() -> Int {
        ids().count
    }

    public override func accessibilityElement(at index: Int) -> Any? {
        let ids = ids()
        guard ids.indices.contains(index) else { return nil }
        return element(ids[index])
    }

    public override func index(ofAccessibilityElement element: Any) -> Int {
        guard let element = element as? JadeUIKitAXElement, element.host === self else {
            return NSNotFound
        }
        return ids().firstIndex(of: element.id) ?? NSNotFound
    }

    // VoiceOver's explicit scroll action recovers offscreen navigation without
    // exposing fake coordinates or reading all offscreen paragraphs upfront.
    public override func accessibilityScroll(_ direction: UIAccessibilityScrollDirection) -> Bool {
        let page: JadeAXDirection
        switch direction {
        case .up, .previous: page = .previous
        case .down, .next: page = .next
        default: return false
        }
        return model.page(page) { [weak self] target in
            guard let object = self?.element(target) else { return }
            // Report only a committed page and request focus last, on its exact target.
            let position = String.localizedStringWithFormat(
                NSLocalizedString("Document block %llu", bundle: .module,
                                  comment: "Position after a VoiceOver scroll"),
                target.block &+ 1)
            UIAccessibility.post(notification: .pageScrolled, argument: position)
            UIAccessibility.post(notification: .layoutChanged, argument: object)
        }
    }

    fileprivate func rectangle(_ id: JadeAXID) -> CGRect? {
        guard model.source?.generation == id.generation else { return nil }
        return model.source?.visibleRect(for: id)
    }

    fileprivate func activate(_ id: JadeAXID) -> Bool {
        guard let source = model.source, source.generation == id.generation,
              source.semantics(for: id)?.hasAction == true else { return false }
        return source.activate(id)
    }

    fileprivate func focusChanged(_ id: JadeAXID?, clearing old: JadeAXID? = nil) {
        model.focusDidChange(id, clearing: old)
    }

    private func ids() -> [JadeAXID] {
        let new = model.ids()
        if new != objectIDs {
            let keep = Set(new)
            objects = objects.filter { keep.contains($0.key) || $0.key == model.focus }
            objectIDs = new
        }
        return new
    }

    private func element(_ id: JadeAXID) -> JadeUIKitAXElement? {
        guard let source = model.source, id.generation == source.generation,
              let semantics = source.semantics(for: id) else { return nil }
        let item = objects[id] ?? JadeUIKitAXElement(id: id, host: self)
        if item.accessibilityLabel != semantics.label { item.accessibilityLabel = semantics.label }
        let traits: UIAccessibilityTraits
        switch semantics.role {
        case .text, .listItem: traits = .staticText
        case .task:
            // UIKit has no checkbox trait. Represent the state without promising activation.
            if #available(iOS 17.0, *) {
                traits = [.toggleButton, .notEnabled]
            } else {
                traits = [.staticText, .notEnabled]
            }
        case .heading: traits = [.header, .staticText]
        case .image: traits = .image
        case .link: traits = .link
        case .button: traits = .button
        }
        if item.accessibilityTraits != traits { item.accessibilityTraits = traits }
        item.accessibilityValue = semantics.value
        objects[id] = item
        return item
    }
}
#endif
