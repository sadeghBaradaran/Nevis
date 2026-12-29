// Draws the app icon into assets/AppIcon.icns (and docs/icon.png for the README): a deep blue macOS
// squircle with the letter nun (ن), the first letter of نویس, "write".
// Run from the project root: swift scripts/icon.swift
import AppKit

func draw(_ px: Int) -> Data {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let s = CGFloat(px) / 1024 // everything below is on Apple's 1024 grid

    // Body: the 824 squircle of the macOS icon grid, with its drop shadow.
    let body = NSRect(x: 100 * s, y: 100 * s, width: 824 * s, height: 824 * s)
    let shape = NSBezierPath(roundedRect: body, xRadius: 185 * s, yRadius: 185 * s)
    NSGraphicsContext.saveGraphicsState()
    let shadow = NSShadow()
    shadow.shadowColor = NSColor(white: 0, alpha: 0.35)
    shadow.shadowBlurRadius = 24 * s
    shadow.shadowOffset = NSSize(width: 0, height: -10 * s)
    shadow.set()
    NSColor.black.setFill()
    shape.fill()
    NSGraphicsContext.restoreGraphicsState()

    NSGraphicsContext.saveGraphicsState()
    shape.addClip()
    NSGradient(colors: [NSColor(srgbRed: 0.13, green: 0.33, blue: 0.62, alpha: 1),
                        NSColor(srgbRed: 0.04, green: 0.11, blue: 0.28, alpha: 1)])!.draw(in: body, angle: -90)
    // Soft light from above, no visible edge.
    NSGradient(colors: [NSColor(white: 1, alpha: 0.09), NSColor(white: 1, alpha: 0)])!
        .draw(in: NSRect(x: body.minX, y: body.midY, width: body.width, height: body.height / 2), angle: -90)

    // The letter, as an outline, so it is centred on its shape and not on its line box.
    let font = CTFontCreateWithName("GeezaPro-Bold" as CFString, 1000, nil)
    var char: UniChar = 0x0646, glyph = CGGlyph()
    precondition(CTFontGetGlyphsForCharacters(font, &char, &glyph, 1), "no glyph for nun")
    let letter = CTFontCreatePathForGlyph(font, glyph, nil)!
    let box = letter.boundingBoxOfPath
    let k = 440 * s / max(box.width, box.height)
    let context = NSGraphicsContext.current!.cgContext
    context.translateBy(x: 512 * s - box.midX * k, y: 512 * s - box.midY * k)
    context.scaleBy(x: k, y: k)
    context.addPath(letter)
    context.setFillColor(.white)
    context.fillPath()
    NSGraphicsContext.restoreGraphicsState()

    // Hairline edge.
    let edge = NSBezierPath(roundedRect: body.insetBy(dx: 1 * s, dy: 1 * s), xRadius: 184 * s, yRadius: 184 * s)
    edge.lineWidth = 2 * s
    NSColor(white: 1, alpha: 0.12).setStroke()
    edge.stroke()

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

let fm = FileManager.default
let set = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("AppIcon.iconset")
try? fm.removeItem(at: set)
try! fm.createDirectory(at: set, withIntermediateDirectories: true)
for base in [16, 32, 128, 256, 512] {
    try! draw(base).write(to: set.appendingPathComponent("icon_\(base)x\(base).png"))
    try! draw(base * 2).write(to: set.appendingPathComponent("icon_\(base)x\(base)@2x.png"))
}
try! draw(256).write(to: URL(fileURLWithPath: "docs/icon.png")) // for the README
let p = Process()
p.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
p.arguments = ["-c", "icns", set.path, "-o", "assets/AppIcon.icns"]
try! p.run()
p.waitUntilExit()
precondition(p.terminationStatus == 0, "iconutil failed")
print("assets/AppIcon.icns, docs/icon.png")
