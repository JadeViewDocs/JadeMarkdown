// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "JadeAppleReader",
    platforms: [.macOS(.v13), .iOS(.v16)],
    products: [.library(name: "JadeAppleReader", targets: ["JadeAppleReader"])],
    targets: [
        .target(name: "CJadeApple"),
        .target(name: "JadeAppleReader", dependencies: ["CJadeApple"], linkerSettings: [
            .linkedLibrary("jade_markdown_apple"),
            .linkedLibrary("c++"),
            .linkedFramework("CoreGraphics"),
            .linkedFramework("CoreText"),
            .linkedFramework("CoreFoundation"),
        ]),
    ]
)
