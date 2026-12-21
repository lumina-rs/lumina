// Draws a text calibration sheet with Core Text and Core Graphics: the text
// AppKit applications on a Mac show.
//
//     swift text_reference_coretext.swift <manifest.json> <pixels> <smoothed|unsmoothed>
//     swift text_reference_coretext.swift desktop-face
//
// Run by `tests/text_calibration.rs`, which documents the manifest and the
// pixels written back. Core Text neither hints nor antialiases by LCD
// subpixels; what a Mac leaves to choose is font smoothing, the thickening
// Core Graphics gives glyphs unless an application turns it off (as a page
// does with `-webkit-font-smoothing: antialiased`), so the caller states it.
// Everything else is a bitmap context's own default.
//
// A variable font is drawn at the instance the manifest pins, where Core
// Text would otherwise choose an optical size from the font size. A font
// with a tracking table (`trak`) is still spaced by it, size by size: Core
// Text has no public switch for that.
//
// `desktop-face` answers with the face the system draws its interface in: a
// line for its family as its file names it, a line for the file, then a line
// for each variation axis but `wght` with the axis's default, as `opsz 28.0`.

import CoreGraphics
import CoreText
import Foundation

struct Sheet: Decodable {
    struct Font: Decodable {
        let family: String
        let weight: Double
        let file: String
        let variations: [String: Double]
    }

    struct Cell: Decodable {
        let text: String
        let family: String
        let weight: Double
        let size: Double
        let ink: [Double]
        let paper: [Double]
        let width: Int
        let height: Int
        let x: Double
        let y: Double
    }

    let scale: Int
    let fonts: [Font]
    let cells: [Cell]
}

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

struct Axis {
    /// The tag as Core Text numbers it: its four characters, big-endian.
    let id: UInt32
    let fallback: Double

    var tag: String {
        String(decoding: [24, 16, 8, 0].map { UInt8(truncatingIfNeeded: id >> $0) }, as: UTF8.self)
    }
}

func axes(of font: CTFont) -> [Axis] {
    let described = CTFontCopyVariationAxes(font) as? [[CFString: Any]] ?? []
    return described.compactMap { axis in
        guard let id = axis[kCTFontVariationAxisIdentifierKey] as? NSNumber,
              let fallback = axis[kCTFontVariationAxisDefaultValueKey] as? NSNumber
        else { return nil }
        return Axis(id: id.uint32Value, fallback: fallback.doubleValue)
    }
}

/// The first face of the font file at `path`.
func face(in path: String) -> CTFontDescriptor {
    let url = URL(fileURLWithPath: path) as CFURL
    guard let first = (CTFontManagerCreateFontDescriptorsFromURL(url) as? [CTFontDescriptor])?.first
    else { fail("\(path) holds no font Core Text reads") }
    return first
}

/// `font` at `size`, a variable font at the instance the manifest pins: its
/// `wght` at the face's weight, every other axis as stated.
func instance(of font: Sheet.Font, _ descriptor: CTFontDescriptor, size: Double) -> CTFont {
    let plain = CTFontCreateWithFontDescriptor(descriptor, size, nil)
    let axes = axes(of: plain)
    if axes.isEmpty {
        return plain
    }
    var pinned: [NSNumber: NSNumber] = [:]
    for axis in axes {
        guard let value = axis.tag == "wght" ? font.weight : font.variations[axis.tag]
        else { fail("\(font.file) varies along \(axis.tag), which the sheet does not pin") }
        pinned[NSNumber(value: axis.id)] = NSNumber(value: value)
    }
    let attributes = [kCTFontVariationAttribute: pinned] as CFDictionary
    let drawn = CTFontCreateCopyWithAttributes(
        plain, size, nil, CTFontDescriptorCreateWithAttributes(attributes))

    // Core Text lists only the axes a font holds off their defaults.
    let held = CTFontCopyVariation(drawn) as NSDictionary? ?? [:]
    for axis in axes {
        let key = NSNumber(value: axis.id)
        let value = (held[key] as? NSNumber)?.doubleValue ?? axis.fallback
        if value != pinned[key]?.doubleValue {
            fail("\(font.file) would draw with \(axis.tag) at \(value)")
        }
    }
    return drawn
}

func colour(_ bytes: [Double], in space: CGColorSpace) -> CGColor {
    guard bytes.count == 3,
          let colour = CGColor(colorSpace: space, components: bytes.map { CGFloat($0 / 255) } + [1])
    else { fail("a colour is three sRGB bytes, not \(bytes)") }
    return colour
}

func draw(_ sheet: Sheet, to pixelsPath: String, smoothed: Bool) {
    var faces: [String: (font: Sheet.Font, descriptor: CTFontDescriptor)] = [:]
    for font in sheet.fonts {
        faces["\(font.family) \(font.weight)"] = (font, face(in: font.file))
    }
    guard let space = CGColorSpace(name: CGColorSpace.sRGB) else { fail("no sRGB colour space") }
    guard FileManager.default.createFile(atPath: pixelsPath, contents: nil),
          let pixels = FileHandle(forWritingAtPath: pixelsPath)
    else { fail("cannot write \(pixelsPath)") }

    let scale = sheet.scale
    for cell in sheet.cells {
        guard let (font, descriptor) = faces["\(cell.family) \(cell.weight)"]
        else { fail("the sheet lists no font for \(cell.family) \(cell.weight)") }
        let drawn = instance(of: font, descriptor, size: cell.size)
        let family = CTFontCopyFamilyName(drawn) as String
        if family != cell.family {
            fail("\(cell.family) would draw as \(family)")
        }

        // Opaque, as a window's own text is drawn; RGBX bytes with no row
        // padding at four bytes a pixel, the first row in memory the top one.
        let (width, height) = (cell.width * scale, cell.height * scale)
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        else { fail("no bitmap context of \(width) by \(height)") }
        context.setFillColor(colour(cell.paper, in: space))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.scaleBy(x: CGFloat(scale), y: CGFloat(scale))
        context.setShouldSmoothFonts(smoothed)

        let attributes = [
            kCTFontAttributeName: drawn,
            kCTForegroundColorAttributeName: colour(cell.ink, in: space),
        ] as CFDictionary
        guard let string = CFAttributedStringCreate(nil, cell.text as CFString, attributes)
        else { fail("no attributed string for \(cell.text)") }
        // Core Graphics counts rows up from the bottom of the cell.
        context.textPosition = CGPoint(x: cell.x, y: Double(cell.height) - cell.y)
        CTLineDraw(CTLineCreateWithAttributedString(string), context)

        guard let bytes = context.data, context.bytesPerRow == width * 4
        else { fail("Core Graphics' pixels are not laid out as expected") }
        var rgba = Data(bytes: bytes, count: width * height * 4)
        for alpha in stride(from: 3, to: rgba.count, by: 4) {
            rgba[alpha] = 255
        }
        pixels.write(rgba)
    }

    let version = ProcessInfo.processInfo.operatingSystemVersion
    #if os(iOS)
    let osName = "iOS"
    #else
    let osName = "macOS"
    #endif
    print("Core Text on \(osName) \(version.majorVersion).\(version.minorVersion), "
        + (smoothed ? "smoothed" : "unsmoothed"))
}

func desktopFace() {
    guard let system = CTFontCreateUIFontForLanguage(.system, 0, nil),
          let file = CTFontCopyAttribute(system, kCTFontURLAttribute) as? URL
    else { fail("Core Text names no file for the system font") }
    // Read back from the file, as every renderer will load it: the system's
    // own handle on the font goes by another family name.
    let font = CTFontCreateWithFontDescriptor(face(in: file.path), 0, nil)
    print(CTFontCopyFamilyName(font) as String)
    print(file.path)
    for axis in axes(of: font) where axis.tag != "wght" {
        print(axis.tag, axis.fallback)
    }
}

let arguments = Array(CommandLine.arguments.dropFirst())
if arguments == ["desktop-face"] {
    desktopFace()
} else if arguments.count == 3, ["smoothed", "unsmoothed"].contains(arguments[2]) {
    let sheet: Sheet
    do {
        let manifest = try Data(contentsOf: URL(fileURLWithPath: arguments[0]))
        sheet = try JSONDecoder().decode(Sheet.self, from: manifest)
    } catch {
        fail("\(arguments[0]): \(error)")
    }
    draw(sheet, to: arguments[1], smoothed: arguments[2] == "smoothed")
} else {
    fail("usage: text_reference_coretext.swift <manifest.json> <pixels> <smoothed|unsmoothed>\n"
        + "       text_reference_coretext.swift desktop-face")
}
