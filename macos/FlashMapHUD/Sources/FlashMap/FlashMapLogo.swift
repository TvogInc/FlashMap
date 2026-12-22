import AppKit
import SwiftUI

enum FlashMapLogo {
    static func menuBarImage() -> NSImage {
        let size = NSSize(width: 22, height: 22)
        let image = NSImage(size: size, flipped: true) { rect in
            let coordinateScale = rect.width / 512

            let bolt = NSBezierPath()
            bolt.move(to: NSPoint(x: 295 * coordinateScale, y: 117 * coordinateScale))
            bolt.line(to: NSPoint(x: 350 * coordinateScale, y: 272 * coordinateScale))
            bolt.line(to: NSPoint(x: 274 * coordinateScale, y: 272 * coordinateScale))
            bolt.line(to: NSPoint(x: 325 * coordinateScale, y: 395 * coordinateScale))
            bolt.line(to: NSPoint(x: 165 * coordinateScale, y: 267 * coordinateScale))
            bolt.line(to: NSPoint(x: 250 * coordinateScale, y: 267 * coordinateScale))
            bolt.close()

            NSColor(red: 0.31, green: 1.0, blue: 0.66, alpha: 1).setFill()
            bolt.fill()
            return true
        }
        image.isTemplate = false
        return image
    }
}
