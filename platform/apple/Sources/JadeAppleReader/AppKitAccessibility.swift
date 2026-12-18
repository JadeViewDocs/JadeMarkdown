#if canImport(AppKit)
import AppKit

@MainActor
private final class JadeAppKitAXElement: NSAccessibilityElement {
    var id: JadeAXID?
    weak var host: JadeAccessibleSurfaceView?

    override func accessibilityPerformPress() -> Bool {
        guard let id else { return false }
        return host?.activate(id) ?? false
    }

    override func accessibilityFrame() -> NSRect {
        guard let id, let host, let rect = host.rectangle(id), host.window != nil else {
            return .zero
        }
        return NSAccessibility.screenRect(fromView: host, rect: rect)
    }

    override func setAccessibilityFocused(_ focused: Bool) {
        guard let id else { return }
        host?.focusChanged(focused ? id : nil, clearing: focused ? nil : id)
    }
}

@MainActor
public class JadeAccessibleSurfaceView: NSView {
    private let model = JadeAXWindow()
    private var objects: [JadeAXID: JadeAppKitAXElement] = [:]
    private var childrenCache: [Any] = []
    private var idsCache: [JadeAXID] = []

    func setDocumentAccessibilitySource(_ source: (any JadeAXSource)?) {
        model.reset(to: source)
        objects.removeAll()
        idsCache.removeAll()
        childrenCache.removeAll()
    }

    public override func isAccessibilityElement() -> Bool { model.source != nil }
    public override func accessibilityRole() -> NSAccessibility.Role? { .group }

    public override func accessibilityChildren() -> [Any]? {
        guard model.source != nil else { return [] }
        let ids = model.ids()
        if idsCache != ids {
            let keep = Set(ids)
            objects = objects.filter { keep.contains($0.key) || $0.key == model.focus }
            idsCache = ids
            childrenCache = ids.compactMap { element($0) }
        }
        return childrenCache
    }

    public override func accessibilityCustomActions() -> [NSAccessibilityCustomAction]? {
        guard let source = model.source else { return nil }
        let ids = model.ids()
        var actions: [NSAccessibilityCustomAction] = []
        if let first = ids.first, source.adjacent(to: first, direction: .previous) != nil {
            actions.append(pageAction(.previous))
        }
        if let last = ids.last, source.adjacent(to: last, direction: .next) != nil {
            actions.append(pageAction(.next))
        }
        return actions.isEmpty ? nil : actions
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

    private func element(_ id: JadeAXID) -> JadeAppKitAXElement? {
        guard let source = model.source,
              let semantics = source.semantics(for: id) else { return nil }
        let object = objects[id] ?? JadeAppKitAXElement()
        object.id = id
        object.host = self
        object.setAccessibilityParent(self)
        object.setAccessibilityLabel(semantics.label)
        let role: NSAccessibility.Role
        switch semantics.role {
        case .text, .listItem: role = .staticText
        case .task: role = .checkBox
        case .heading: role = NSAccessibility.Role(rawValue: "AXHeading")
        case .image: role = .image
        case .link: role = .link
        case .button: role = .button
        }
        object.setAccessibilityRole(role)
        if let checked = semantics.checked { object.setAccessibilityValue(NSNumber(value: checked)) }
        else if let value = semantics.value { object.setAccessibilityValue(value) }
        objects[id] = object
        return object
    }

    private func pageAction(_ direction: JadeAXDirection) -> NSAccessibilityCustomAction {
        let name = direction == .next
            ? NSLocalizedString("Next document section", comment: "Accessibility navigation")
            : NSLocalizedString("Previous document section", comment: "Accessibility navigation")
        return NSAccessibilityCustomAction(name: name) { [weak self] in
            self?.model.page(direction) { [weak self] target in
                guard let self else { return }
                _ = self.accessibilityChildren()
                guard let object = self.objects[target] else { return }
                NSAccessibility.post(element: self, notification: .layoutChanged, userInfo: [.uiElements: [object]])
            } ?? false
        }
    }
}
#endif
