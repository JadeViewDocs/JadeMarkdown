import XCTest
import Foundation
import ImageIO
import JadeAppleReader
#if os(macOS)
import AppKit
#else
import UIKit
#endif

final class SDKSmokeTests: XCTestCase {
    func testOpensAndRendersMarkdownFromPackagedSDK() async throws {
        try await renderAndReadDocument()
    }

    @MainActor
    private func renderAndReadDocument() throws {
        let fixture = try XCTUnwrap(Bundle.module.url(forResource: "document", withExtension: "md"))
        let source = try String(contentsOf: fixture, encoding: .utf8)
        let bounds = CGRect(x: 0, y: 0, width: 760, height: 900)
        #if os(macOS)
        _ = NSApplication.shared
        #endif
        let view = JadeReaderView(frame: bounds)
        XCTAssertTrue(view.open(source, resourceRoot: fixture.deletingLastPathComponent()))
        let png: Data
        let labels: [String]
        #if os(macOS)
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(bounds.width), pixelsHigh: Int(bounds.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        ))
        let context = try XCTUnwrap(NSGraphicsContext(bitmapImageRep: bitmap))
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        view.draw(bounds)
        NSGraphicsContext.restoreGraphicsState()
        png = try XCTUnwrap(bitmap.representation(using: NSBitmapImageRep.FileType.png, properties: [:]))
        labels = (view.accessibilityChildren() ?? []).compactMap {
            ($0 as? NSAccessibilityElement)?.accessibilityLabel()
        }
        #else
        view.contentScaleFactor = 1
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let image = UIGraphicsImageRenderer(bounds: bounds, format: format).image { _ in
            view.draw(bounds)
        }
        png = try XCTUnwrap(image.pngData())
        labels = (0..<view.accessibilityElementCount()).compactMap {
            (view.accessibilityElement(at: $0) as? UIAccessibilityElement)?.accessibilityLabel
        }
        #endif

        let output = labels.joined(separator: "\n").precomposedStringWithCanonicalMapping
        for marker in [
            "SDK-LOAD-HEADING", "测试正文", "SDK-LIST-ITEM", "SDK-TASK-OPEN",
            "SDK-TASK-DONE", "SDK-QUOTE", "SDK-TABLE-BODY", "SDK-LINK-LABEL",
            "SDK-IMAGE-ALT", "SDK_CODE_VALUE", "SDK-HTML-INLINE", "SDK-HTML-BLOCK",
        ] {
            XCTAssertTrue(output.contains(marker), "Missing rendered accessibility text: \(marker)")
        }
        XCTAssertFalse(output.contains("<mark>"), "Allowlisted HTML was not parsed")
        XCTAssertGreaterThan(png.count, 4_000, "Render PNG is unexpectedly small")
        let fixtureImage = try XCTUnwrap(Bundle.module.url(forResource: "pixel", withExtension: "png"))
        try assertFixtureColors(try Data(contentsOf: fixtureImage), appearIn: png)
        let screenshot = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
        screenshot.name = "jade-sdk-document"
        screenshot.lifetime = .keepAlways
        add(screenshot)
    }

    private func pixels(_ png: Data) throws -> [UInt8] {
        let source = try XCTUnwrap(CGImageSourceCreateWithData(png as CFData, nil))
        let image = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        var bytes = [UInt8](repeating: 0, count: image.width * image.height * 4)
        try bytes.withUnsafeMutableBytes { storage in
            let context = try XCTUnwrap(CGContext(
                data: storage.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8,
                bytesPerRow: image.width * 4, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
            ))
            context.interpolationQuality = .none
            context.setBlendMode(.copy)
            context.draw(image, in: CGRect(x: 0, y: 0, width: CGFloat(image.width), height: CGFloat(image.height)))
        }
        return bytes
    }

    private func assertFixtureColors(_ fixture: Data, appearIn screenshot: Data) throws {
        let original = try pixels(fixture)
        let captured = try pixels(screenshot)
        func matches(_ bytes: [UInt8], _ offset: Int, _ color: [UInt8]) -> Bool {
            (0..<3).allSatisfy { abs(Int(bytes[offset + $0]) - Int(color[$0])) <= 3 }
        }
        let first = Array(original[0..<3])
        let other = try XCTUnwrap(stride(from: 4, to: original.count, by: 4).first {
            !matches(original, $0, first)
        }, "Fixture must contain at least two distinct colors")
        for color in [first, Array(original[other..<(other + 3)])] {
            let count = stride(from: 0, to: captured.count, by: 4).reduce(0) {
                $0 + (matches(captured, $1, color) ? 1 : 0)
            }
            XCTAssertGreaterThanOrEqual(count, 20, "Local PNG color absent from rendered view: \(color)")
        }
    }
}
