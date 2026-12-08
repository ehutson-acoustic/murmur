// swift-tools-version:6.0
import PackageDescription

// The Rust engine is built first (`cargo build --release -p murmur-core`) into
// ../target/release/libmurmur_core.a; scripts/build-app.sh does both steps.
let rustLib = Context.packageDirectory + "/../target/release"

let package = Package(
    name: "Murmur",
    platforms: [.macOS(.v14)],
    targets: [
        .systemLibrary(name: "CMurmur", path: "Sources/CMurmur"),
        .executableTarget(
            name: "Murmur",
            dependencies: ["CMurmur"],
            path: "Sources/Murmur",
            linkerSettings: [
                .unsafeFlags(["-L", rustLib]),
                .linkedLibrary("murmur_core"),
                .linkedLibrary("c++"),
                .linkedLibrary("iconv"),
                .linkedFramework("Accelerate"),
                .linkedFramework("Metal"),
                .linkedFramework("MetalKit"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("CoreAudio"),
                .linkedFramework("Carbon"),
                .linkedFramework("ApplicationServices"),
            ]
        ),
    ],
    swiftLanguageModes: [.v5]
)
