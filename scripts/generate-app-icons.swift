import AppKit
import Foundation

let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
let output = root.appendingPathComponent("assets/flashmap-icon.png")
let iconSet = root.appendingPathComponent("assets/FlashMap.iconset")
let size = 1024

try FileManager.default.createDirectory(at: output.deletingLastPathComponent(), withIntermediateDirectories: true)
try FileManager.default.createDirectory(at: iconSet, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: iconSet) }

let bitmap = NSBitmapImageRep(
    bitmapDataPlanes: nil,
    pixelsWide: size,
    pixelsHigh: size,
    bitsPerSample: 8,
    samplesPerPixel: 4,
    hasAlpha: true,
    isPlanar: false,
    colorSpaceName: .deviceRGB,
    bytesPerRow: 0,
    bitsPerPixel: 0
)!
NSGraphicsContext.saveGraphicsState()
let context = NSGraphicsContext(bitmapImageRep: bitmap)!
NSGraphicsContext.current = context
context.imageInterpolation = .high
context.cgContext.clear(CGRect(x: 0, y: 0, width: size, height: size))
context.cgContext.translateBy(x: 0, y: CGFloat(size))
context.cgContext.scaleBy(x: 2, y: -2)

let tile = NSBezierPath(roundedRect: NSRect(x: 20, y: 20, width: 472, height: 472), xRadius: 112, yRadius: 112)
tile.addClip()
NSGradient(colors: [
    NSColor(calibratedRed: 0.22, green: 0.91, blue: 1, alpha: 1),
    NSColor(calibratedRed: 0.055, green: 0.56, blue: 0.98, alpha: 1),
    NSColor(calibratedRed: 0.035, green: 0.22, blue: 0.78, alpha: 1)
])!.draw(in: NSRect(x: 0, y: 0, width: 512, height: 512), angle: 45)

let surface = NSBezierPath(roundedRect: NSRect(x: 30, y: 30, width: 452, height: 452), xRadius: 100, yRadius: 100)
NSGradient(colors: [
    NSColor(calibratedWhite: 1, alpha: 0.22),
    NSColor(calibratedRed: 0.68, green: 0.93, blue: 1, alpha: 0.025),
    NSColor(calibratedRed: 0.02, green: 0.12, blue: 0.60, alpha: 0.16)
])!.draw(in: surface, angle: 55)
surface.lineWidth = 2
NSColor(calibratedWhite: 1, alpha: 0.34).setStroke()
surface.stroke()

let upperGloss = NSBezierPath()
upperGloss.move(to: NSPoint(x: 27, y: 350))
upperGloss.curve(
    to: NSPoint(x: 485, y: 350),
    controlPoint1: NSPoint(x: 138, y: 487),
    controlPoint2: NSPoint(x: 380, y: 470)
)
upperGloss.line(to: NSPoint(x: 485, y: 488))
upperGloss.line(to: NSPoint(x: 27, y: 488))
upperGloss.close()
NSGradient(colors: [
    NSColor(calibratedWhite: 1, alpha: 0.16),
    NSColor(calibratedWhite: 1, alpha: 0)
])!.draw(in: upperGloss, angle: 90)

let topEdgeHighlight = NSBezierPath()
topEdgeHighlight.move(to: NSPoint(x: 66, y: 438))
topEdgeHighlight.curve(
    to: NSPoint(x: 430, y: 443),
    controlPoint1: NSPoint(x: 146, y: 486),
    controlPoint2: NSPoint(x: 333, y: 480)
)
topEdgeHighlight.lineWidth = 19
NSColor(calibratedWhite: 1, alpha: 0.12).setStroke()
topEdgeHighlight.stroke()
topEdgeHighlight.lineWidth = 5
NSColor(calibratedWhite: 1, alpha: 0.60).setStroke()
topEdgeHighlight.stroke()

let lowerEdgeHighlight = NSBezierPath()
lowerEdgeHighlight.move(to: NSPoint(x: 79, y: 83))
lowerEdgeHighlight.curve(
    to: NSPoint(x: 420, y: 79),
    controlPoint1: NSPoint(x: 165, y: 33),
    controlPoint2: NSPoint(x: 348, y: 34)
)
lowerEdgeHighlight.lineWidth = 11
NSColor(calibratedRed: 0.53, green: 0.91, blue: 1, alpha: 0.20).setStroke()
lowerEdgeHighlight.stroke()
lowerEdgeHighlight.lineWidth = 2
NSColor(calibratedWhite: 1, alpha: 0.46).setStroke()
lowerEdgeHighlight.stroke()

let sideRefraction = NSBezierPath()
sideRefraction.move(to: NSPoint(x: 448, y: 344))
sideRefraction.curve(
    to: NSPoint(x: 448, y: 164),
    controlPoint1: NSPoint(x: 469, y: 291),
    controlPoint2: NSPoint(x: 468, y: 217)
)
sideRefraction.lineWidth = 4
NSColor(calibratedRed: 0.70, green: 0.96, blue: 1, alpha: 0.30).setStroke()
sideRefraction.stroke()

let bolt = NSBezierPath()
bolt.move(to: NSPoint(x: 305, y: 82))
bolt.line(to: NSPoint(x: 374, y: 276))
bolt.line(to: NSPoint(x: 279, y: 276))
bolt.line(to: NSPoint(x: 342, y: 430))
bolt.line(to: NSPoint(x: 142, y: 270))
bolt.line(to: NSPoint(x: 248, y: 270))
bolt.close()

NSGradient(colors: [
    NSColor(calibratedRed: 0.34, green: 1, blue: 0.68, alpha: 0.30),
    NSColor(calibratedRed: 0.20, green: 0.96, blue: 0.78, alpha: 0.10),
    NSColor(calibratedRed: 0.20, green: 0.96, blue: 0.78, alpha: 0)
])!.draw(
    fromCenter: NSPoint(x: 256, y: 273),
    radius: 24,
    toCenter: NSPoint(x: 256, y: 273),
    radius: 174,
    options: []
)

let boltShadow = NSShadow()
boltShadow.shadowColor = NSColor(calibratedRed: 0.04, green: 0.45, blue: 0.20, alpha: 0.65)
boltShadow.shadowBlurRadius = 12
boltShadow.shadowOffset = NSSize(width: 0, height: -5)
boltShadow.set()
NSGradient(colors: [
    NSColor(calibratedRed: 0.78, green: 1, blue: 0.87, alpha: 0.98),
    NSColor(calibratedRed: 0.37, green: 1, blue: 0.60, alpha: 0.94),
    NSColor(calibratedRed: 0.08, green: 0.76, blue: 0.35, alpha: 0.97)
])!.draw(in: bolt, angle: 55)
NSShadow().set()
bolt.lineWidth = 2.5
NSColor(calibratedRed: 0.88, green: 1, blue: 0.94, alpha: 0.94).setStroke()
bolt.stroke()

NSGraphicsContext.saveGraphicsState()
bolt.addClip()
let boltReflection = NSBezierPath(ovalIn: NSRect(x: 228, y: 333, width: 170, height: 128))
NSGradient(colors: [
    NSColor(calibratedWhite: 1, alpha: 0.56),
    NSColor(calibratedWhite: 1, alpha: 0)
])!.draw(in: boltReflection, angle: 45)
let boltGlint = NSBezierPath()
boltGlint.move(to: NSPoint(x: 330, y: 407))
boltGlint.curve(
    to: NSPoint(x: 285, y: 300),
    controlPoint1: NSPoint(x: 314, y: 373),
    controlPoint2: NSPoint(x: 297, y: 329)
)
boltGlint.lineWidth = 7
NSColor(calibratedWhite: 1, alpha: 0.88).setStroke()
boltGlint.stroke()
NSGraphicsContext.restoreGraphicsState()

NSGraphicsContext.restoreGraphicsState()

let png = bitmap.representation(using: .png, properties: [:])!
try png.write(to: output)

func run(_ executable: String, _ arguments: [String]) throws {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: executable)
    process.arguments = arguments
    try process.run()
    process.waitUntilExit()
    guard process.terminationStatus == 0 else {
        throw NSError(domain: "FlashMapIconGeneration", code: Int(process.terminationStatus))
    }
}

let iconSizes: [(String, Int)] = [
    ("icon_16x16.png", 16), ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32), ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128), ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256), ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512), ("icon_512x512@2x.png", 1024)
]
for (name, pixels) in iconSizes {
    try run("/usr/bin/sips", ["-z", "\(pixels)", "\(pixels)", output.path, "--out", iconSet.appendingPathComponent(name).path])
}
try run("/usr/bin/iconutil", ["-c", "icns", iconSet.path, "-o", root.appendingPathComponent("macos/FlashMapHUD/AppIcon.icns").path])

var ico = Data([0, 0, 1, 0, 6, 0])
var images = [Data]()
let icoSizes: [(Int, String)] = [
    (16, "icon_16x16.png"), (32, "icon_32x32.png"),
    (48, "icon_48x48.png"), (64, "icon_32x32@2x.png"),
    (128, "icon_128x128.png"), (256, "icon_128x128@2x.png")
]
for (pixels, name) in icoSizes {
    let path = iconSet.appendingPathComponent(name)
    if pixels == 48 {
        try run("/usr/bin/sips", ["-z", "48", "48", output.path, "--out", path.path])
    }
    let data = try Data(contentsOf: path)
    images.append(data)
}
var offset = 6 + images.count * 16
for (index, image) in images.enumerated() {
    let pixels = icoSizes[index].0
    ico.append(contentsOf: [pixels == 256 ? 0 : UInt8(pixels), pixels == 256 ? 0 : UInt8(pixels), 0, 0])
    ico.append(contentsOf: [1, 0, 32, 0])
    ico.append(contentsOf: withUnsafeBytes(of: UInt32(image.count).littleEndian, Array.init))
    ico.append(contentsOf: withUnsafeBytes(of: UInt32(offset).littleEndian, Array.init))
    offset += image.count
}
for image in images {
    ico.append(image)
}
try ico.write(to: root.appendingPathComponent("assets/flashmap-icon.ico"))
let websiteAssets = root.appendingPathComponent("website/assets")
try FileManager.default.createDirectory(at: websiteAssets, withIntermediateDirectories: true)
for icon in ["flashmap-icon.png", "flashmap-icon.ico"] {
    let source = root.appendingPathComponent("assets/\(icon)")
    let destination = websiteAssets.appendingPathComponent(icon)
    if FileManager.default.fileExists(atPath: destination.path) {
        try FileManager.default.removeItem(at: destination)
    }
    try FileManager.default.copyItem(at: source, to: destination)
}
print("Generated \(output.path), app icon, and Windows icon.")
