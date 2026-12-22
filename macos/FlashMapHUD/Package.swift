// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "FlashMap",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "FlashMap", targets: ["FlashMap"]),
    ],
    targets: [
        .executableTarget(
            name: "FlashMap",
            path: "Sources/FlashMap",
            resources: [
                .process("Resources/MenuBarIcon.png")
            ]
        ),
    ]
)
