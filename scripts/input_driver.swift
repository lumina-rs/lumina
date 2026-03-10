// input_driver.swift - Low-level mouse event driver for macOS.
// Compiled and cached by interact_and_capture.sh on first use.
//
// Usage:
//   input_driver move X Y
//   input_driver click X Y
//   input_driver press X Y
//   input_driver release X Y
//   input_driver drag X Y
//   input_driver scroll DY DX

import Foundation
import CoreGraphics

let args = CommandLine.arguments
guard args.count >= 2 else {
    fputs("Usage: input_driver <move|click|press|release|drag|scroll> X Y\n", stderr)
    exit(1)
}

func getPoint() -> CGPoint {
    guard args.count >= 4, let x = Double(args[2]), let y = Double(args[3]) else {
        fputs("Expected: X Y coordinates\n", stderr)
        exit(1)
    }
    return CGPoint(x: x, y: y)
}

func post(_ type: CGEventType, at point: CGPoint) {
    guard let event = CGEvent(mouseEventSource: nil, mouseType: type,
                              mouseCursorPosition: point, mouseButton: .left) else {
        fputs("Failed to create CGEvent (check Accessibility permissions)\n", stderr)
        exit(1)
    }
    event.post(tap: .cghidEventTap)
}

switch args[1] {
case "move":
    post(.mouseMoved, at: getPoint())
case "click":
    let p = getPoint()
    post(.leftMouseDown, at: p)
    usleep(50_000)
    post(.leftMouseUp, at: p)
case "press":
    post(.leftMouseDown, at: getPoint())
case "release":
    post(.leftMouseUp, at: getPoint())
case "drag":
    post(.leftMouseDragged, at: getPoint())
case "scroll":
    guard args.count >= 4, let dy = Int32(args[2]), let dx = Int32(args[3]) else {
        fputs("Expected: DY DX scroll values\n", stderr)
        exit(1)
    }
    if let event = CGEvent(scrollWheelEvent2Source: nil, units: .pixel,
                           wheelCount: 2, wheel1: dy, wheel2: dx, wheel3: 0) {
        event.post(tap: .cghidEventTap)
    }
default:
    fputs("Unknown command: \(args[1])\n", stderr)
    exit(1)
}
