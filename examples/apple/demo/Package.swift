// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "JadeAppleExamples",
    platforms: [.macOS(.v13), .iOS(.v16)],
    products: [
        .executable(name: "JadeMacReaderDemo", targets: ["JadeMacReaderDemo"]),
        .library(name: "JadeUIKitReaderDemo", targets: ["JadeUIKitReaderDemo"]),
    ],
    dependencies: [.package(path: "../../../platform/apple")],
    targets: [
        .executableTarget(name: "JadeMacReaderDemo", dependencies: [
            .product(name: "JadeAppleReader", package: "apple"),
        ]),
        .target(name: "JadeUIKitReaderDemo", dependencies: [
            .product(name: "JadeAppleReader", package: "apple"),
        ]),
    ]
)
