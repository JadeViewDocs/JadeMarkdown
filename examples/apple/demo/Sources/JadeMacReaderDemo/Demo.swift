#if os(macOS)
import AppKit
import JadeAppleReader

@MainActor
final class DemoDelegate: NSObject, NSApplicationDelegate {
    private var window: NSWindow?

    func applicationDidFinishLaunching(_ notification: Notification) {
        let frame = CGRect(x: 0, y: 0, width: 840, height: 640)
        let window = NSWindow(contentRect: frame, styleMask: [.titled, .closable, .resizable],
                              backing: .buffered, defer: false)
        let reader = JadeReaderView(frame: CGRect(origin: .zero, size: frame.size))
        reader.autoresizingMask = [.width, .height]
        reader.onOpenLink = { target in
            guard let url = URL(string: target), ["https", "http"].contains(url.scheme?.lowercased() ?? "")
            else { return false }
            return NSWorkspace.shared.open(url)
        }
        window.contentView = reader
        window.title = "JadeMarkdown Reader"
        if let path = CommandLine.arguments.dropFirst().first {
            let file = URL(fileURLWithPath: path)
            if let markdown = try? String(contentsOf: file, encoding: .utf8) {
                reader.open(markdown, resourceRoot: file.deletingLastPathComponent())
                window.title = file.lastPathComponent
            } else {
                reader.open("# Could not open the file\nChoose a readable UTF-8 Markdown file.")
            }
        } else {
            reader.open("# JadeMarkdown\n\n1. Read this paragraph.\n2. Try a [link](https://example.com).\n\n- [x] Native reader\n\n```rust\nfn main() {}\n```")
        }
        self.window = window
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

@main
enum Entry {
    @MainActor static func main() {
        let app = NSApplication.shared
        let delegate = DemoDelegate()
        app.setActivationPolicy(.regular)
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }
}
#endif
