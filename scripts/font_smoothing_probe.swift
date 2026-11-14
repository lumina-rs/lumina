// Measures what Core Graphics' font smoothing does to a glyph: the numbers
// `src/math/glyph_dilation.rs` holds.
//
//     swift font_smoothing_probe.swift <font file>
//
// Each glyph is drawn twice into an opaque sRGB bitmap context, smoothed and
// unsmoothed, with sub-pixel positioning on and its baseline between pixel
// rows, where Core Graphics fits nothing to the grid. A pixel's distance from
// paper to ink is its coverage, so a stem's edges can be read to a hundredth
// of a pixel. Printed, for a font whose capital I is one upright stem:
//
// 1. How far smoothing moves each side of that stem, by size and ink: the
//    distance per em, the most it reaches, and where the growth goes (equally
//    to both sides, all of it upward). Its ends are read from their ink, so
//    the stem's bevelled corners show as ends a little nearer. Sizes start
//    where the stem is wider than a pixel: a narrower one can lie inside a
//    single pixel, which hides where its sides are.
// 2. The grey levels at which the distance steps, from grey 80: a darker
//    ink on black leaves too few levels between paper and ink to read an
//    edge by.
// 3. What smoothing adds to the ink of I, o and x. Moving an outline along
//    its normals would give a round or a leaning letter less than moving it
//    sideways and vertically does.

import CoreGraphics
import CoreText
import Foundation

guard CommandLine.arguments.count == 2 else {
    FileHandle.standardError.write(Data("usage: font_smoothing_probe.swift <font file>\n".utf8))
    exit(1)
}
let url = URL(fileURLWithPath: CommandLine.arguments[1]) as CFURL
guard let descriptor = (CTFontManagerCreateFontDescriptorsFromURL(url) as? [CTFontDescriptor])?.first,
      let space = CGColorSpace(name: CGColorSpace.sRGB)
else {
    FileHandle.standardError.write(Data("\(CommandLine.arguments[1]) holds no font Core Text reads\n".utf8))
    exit(1)
}

func grey(_ level: Int) -> CGColor {
    let value = CGFloat(level) / 255
    return CGColor(colorSpace: space, components: [value, value, value, 1])!
}

/// The coverage of `glyph` drawn at `size` px per em in grey `ink` on grey
/// `paper`, row by row from the top.
func coverage(_ glyph: String, size: Double, ink: Int, paper: Int, smoothed: Bool) -> [[Double]] {
    let side = Int((size * 1.6).rounded(.up)) + 16
    let context = CGContext(
        data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
        space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
    context.setFillColor(grey(paper))
    context.fill(CGRect(x: 0, y: 0, width: side, height: side))
    context.setShouldSmoothFonts(smoothed)
    context.setAllowsFontSubpixelPositioning(true)
    context.setShouldSubpixelPositionFonts(true)
    context.setAllowsFontSubpixelQuantization(false)
    context.setShouldSubpixelQuantizeFonts(false)
    let attributes = [
        kCTFontAttributeName: CTFontCreateWithFontDescriptor(descriptor, size, nil),
        kCTForegroundColorAttributeName: grey(ink),
    ] as CFDictionary
    let line = CTLineCreateWithAttributedString(CFAttributedStringCreate(nil, glyph as CFString, attributes)!)
    context.textPosition = CGPoint(x: 8.37, y: 8.5 + (size * 0.3).rounded())
    CTLineDraw(line, context)
    let bytes = context.data!.assumingMemoryBound(to: UInt8.self)
    return (0..<side).map { row in
        (0..<side).map { column in
            (Double(bytes[(row * side + column) * 4]) - Double(paper)) / Double(ink - paper)
        }
    }
}

struct Stem {
    var left = 0.0, right = 0.0, top = 0.0, bottom = 0.0
}

/// An upright stem's sides, from the first and last pixel it touches across
/// the rows it crosses whole, and its ends, from the ink of the rows past
/// those as rows of its width.
func stem(_ coverage: [[Double]]) -> Stem {
    let rows = coverage.map { $0.reduce(0, +) }
    let widest = rows.max()!
    let whole = rows.indices.filter { rows[$0] > widest * 0.98 }
    let across = coverage[0].indices.map { x in
        whole.map { coverage[$0][x] }.reduce(0, +) / Double(whole.count)
    }
    let first = across.firstIndex { $0 > 0 }!
    let last = across.lastIndex { $0 > 0 }!
    let width = across.reduce(0, +)
    let (top, bottom) = (whole.first!, whole.last!)
    return Stem(
        left: Double(first) + 1 - across[first],
        right: Double(last) + across[last],
        top: Double(top) - rows[..<top].reduce(0, +) / width,
        bottom: Double(bottom) + 1 + rows[(bottom + 1)...].reduce(0, +) / width)
}

func format(_ value: Double, _ digits: Int = 3) -> String {
    String(format: "%7.\(digits)f", value)
}

print("1. How far each side of a capital I moves, in pixels")
print("    px/em  ink      left   right      up    foot    per em")
for size in [13.0, 16, 20, 26, 32, 48, 64, 128] {
    for (ink, paper) in [(0, 255), (255, 0)] {
        let plain = stem(coverage("I", size: size, ink: ink, paper: paper, smoothed: false))
        let thick = stem(coverage("I", size: size, ink: ink, paper: paper, smoothed: true))
        let sideways = ((plain.left - thick.left) + (thick.right - plain.right)) / 2
        print("  \(format(size, 0))  \(ink == 0 ? "black" : "white")"
            + format(plain.left - thick.left) + format(thick.right - plain.right)
            + format(plain.top - thick.top) + format(thick.bottom - plain.bottom)
            + " " + format(sideways / size, 5))
    }
}

print("\n2. The distance by grey level, at 16 px per em on black: each run of levels and its distance")
var run: (from: Int, distances: [Double])? = nil
func close(_ run: (from: Int, distances: [Double]), before level: Int) {
    let mean = run.distances.reduce(0, +) / Double(run.distances.count)
    print("   greys \(run.from) to \(level - 1): \(format(mean)) px, \(format(mean / 16, 5)) per em")
}
for level in 80...255 {
    let plain = stem(coverage("I", size: 16, ink: level, paper: 0, smoothed: false))
    let thick = stem(coverage("I", size: 16, ink: level, paper: 0, smoothed: true))
    let distance = ((thick.right - thick.left) - (plain.right - plain.left)) / 2
    if let open = run, abs(distance - open.distances.reduce(0, +) / Double(open.distances.count)) < 0.02 {
        run = (open.from, open.distances + [distance])
    } else {
        if let open = run { close(open, before: level) }
        run = (level, [distance])
    }
}
if let open = run { close(open, before: 256) }

print("\n3. Smoothed ink over unsmoothed ink at 40 px per em")
for glyph in ["I", "o", "x"] {
    var gains: [String] = []
    for (ink, paper) in [(0, 255), (255, 0)] {
        let ink_of = { (smoothed: Bool) in
            coverage(glyph, size: 40, ink: ink, paper: paper, smoothed: smoothed).joined().reduce(0, +)
        }
        gains.append("\(ink == 0 ? "black" : "white") \(format(ink_of(true) / ink_of(false), 4))")
    }
    print("   \(glyph): " + gains.joined(separator: ", "))
}
