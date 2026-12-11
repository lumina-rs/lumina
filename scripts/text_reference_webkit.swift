// Offscreen WebKit (Safari) runner for Lumina's text calibration job.
//
// Opens the loopback calibration URL passed as argv[1] in an offscreen
// WKWebView (using macOS's system WebKit.framework, the same engine Safari
// renders pages with) and runs until the parent harness terminates it after
// receiving the page's `/pixels` POST.
//
// Usage: swift scripts/text_reference_webkit.swift <url>

import AppKit
import Foundation
import WebKit

guard CommandLine.arguments.count >= 2, let url = URL(string: CommandLine.arguments[1]) else {
    fputs("usage: text_reference_webkit.swift <url>\n", stderr)
    exit(2)
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)

let config = WKWebViewConfiguration()
if let safariPlist = Bundle(path: "/Applications/Safari.app")?.infoDictionary,
   let shortVer = safariPlist["CFBundleShortVersionString"] as? String {
    config.applicationNameForUserAgent = "Version/\(shortVer) Safari"
}

class NavigationGuard: NSObject, WKNavigationDelegate {
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        fputs("WebKit navigation failed: \(error.localizedDescription)\n", stderr)
        NSApp.terminate(nil)
    }

    func webView(
        _ webView: WKWebView,
        didFailProvisionalNavigation navigation: WKNavigation!,
        withError error: Error
    ) {
        fputs("WebKit provisional navigation failed: \(error.localizedDescription)\n", stderr)
        NSApp.terminate(nil)
    }
}

let guardDelegate = NavigationGuard()
let webView = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 600), configuration: config)
webView.navigationDelegate = guardDelegate

// Hosting in an offscreen borderless window ensures WebKit initializes its
// backing scale factor and 2D canvas context without stealing focus or
// flashing a visible window.
let window = NSWindow(
    contentRect: NSRect(x: -10000, y: -10000, width: 800, height: 600),
    styleMask: [.borderless],
    backing: .buffered,
    defer: false
)
window.contentView = webView
window.orderBack(nil)

webView.load(URLRequest(url: url))
app.run()
