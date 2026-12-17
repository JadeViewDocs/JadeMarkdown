#if canImport(UIKit)
import JadeAppleReader
import UIKit

/// Use as the window's root view controller in a UIKit application target.
@MainActor
public final class ReaderViewController: UIViewController {
    private let markdown: String
    private let resourceRoot: URL?

    public init(markdown: String, resourceRoot: URL? = nil) {
        self.markdown = markdown
        self.resourceRoot = resourceRoot
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    public required init?(coder: NSCoder) { fatalError("Use init(markdown:resourceRoot:)") }

    public override func loadView() {
        let container = UIView()
        container.backgroundColor = .systemBackground
        let reader = JadeReaderView(frame: .zero)
        reader.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(reader)
        let safe = container.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            reader.leadingAnchor.constraint(equalTo: safe.leadingAnchor),
            reader.trailingAnchor.constraint(equalTo: safe.trailingAnchor),
            reader.topAnchor.constraint(equalTo: safe.topAnchor),
            reader.bottomAnchor.constraint(equalTo: safe.bottomAnchor),
        ])
        reader.onOpenLink = { target in
            guard let url = URL(string: target), ["https", "http"].contains(url.scheme?.lowercased() ?? ""),
                  UIApplication.shared.canOpenURL(url) else { return false }
            UIApplication.shared.open(url)
            return true
        }
        reader.open(markdown, resourceRoot: resourceRoot)
        view = container
    }
}
#endif
