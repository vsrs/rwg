// gui-smoke for macOS (ADR-0249): `cargo run -p xtask -- gui-smoke` builds
// this with `swiftc` and runs it. It launches `examples/smoke` and
// `examples/windows`, drives them with real input (CGEvent) and checks the
// outcome from outside the process: the `SMOKE ...` / `WINDOWS ...` lines
// the pages print, the windows the process has (CGWindowList), and the
// accessibility tree as VoiceOver reads it (AXUIElement).
// SplitButton adds nested/sibling popup lifecycle, grouped select, editor
// composition and cross-window focus checks. Calculator checks the native
// material, graph/trace captures and clipboard shortcut in both themes.
//
//   gui_smoke <smoke binary> <windows binary> <screenshot dir> <titlebar-system binary>
//             <dialog binary> <titlebar-sidebar binary> <split-button binary>
//             <calculator binary> <system-dialogs binary> <drag-drop binary> <native-drag example>
//
// Needs the terminal (or the editor running it) to have Accessibility
// (input, AX) and Screen Recording (screenshots) rights. Run it on an idle
// desktop, without touching the mouse.

import ApplicationServices
import CoreGraphics
import Foundation
import AppKit
import Carbon

setbuf(stdout, nil)

// The smoke page's geometry contract - keep in sync with `examples/smoke`.
let titleH = 36.0
let captionW = 46.0
let tip = (20.0 + 70.0, titleH + 20.0 + 15.0)
let select = (20.0 + 80.0, titleH + 80.0 + 10.0)
let button = (20.0 + 60.0, titleH + 140.0 + 15.0)

var failures = 0
let shots = CommandLine.arguments[3]

func step(_ name: String, _ ok: Bool, _ detail: String = "") {
    print((ok ? "  ok    " : "  FAIL  ") + name + (detail.isEmpty ? "" : "  (" + detail + ")"))
    if !ok { failures += 1 }
}

// --- the app under test ---------------------------------------------------

final class App {
    let process = Process()
    private var lines: [String] = []
    private var partial = ""
    private let lock = NSLock()

    init(_ path: String, appearance: String? = nil, arguments: [String] = ["--gui-smoke"]) throws {
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = arguments
        if let appearance { process.arguments!.append("--gui-smoke-" + appearance.lowercased()) }
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = pipe
        pipe.fileHandleForReading.readabilityHandler = { [weak self] h in
            // Stop watching closed pipes. Repeated EOF notifications from
            // earlier examples can starve the next application's log reader.
            guard let self else { h.readabilityHandler = nil; return }
            let data = h.availableData
            guard !data.isEmpty else { h.readabilityHandler = nil; return }
            guard let s = String(data: data, encoding: .utf8) else { return }
            self.lock.lock()
            self.partial += s
            while let newline = self.partial.firstIndex(of: "\n") {
                let l = self.partial[..<newline]
                print("    | " + l)
                if l.hasPrefix("[rwg/script.console/"), let end = l.firstIndex(of: "]") {
                    let message = String(l[l.index(after: end)...]).trimmingCharacters(in: .whitespaces)
                    let decoded = message.data(using: .utf8).flatMap { try? JSONSerialization.jsonObject(with: $0, options: .fragmentsAllowed) } as? String
                    self.lines.append(decoded ?? message)
                } else { self.lines.append(String(l)) }
                self.partial.removeSubrange(...newline)
            }
            self.lock.unlock()
        }
        try process.run()
    }

    var pid: pid_t { process.processIdentifier }

    /// Wait for a printed line starting with `prefix`; consume it.
    func line(_ prefix: String, _ secs: Double = 5, containing parts: [String] = []) -> Bool {
        poll(secs) {
            self.lock.lock(); defer { self.lock.unlock() }
            if let i = self.lines.firstIndex(where: { line in line.hasPrefix(prefix) && parts.allSatisfy { line.contains($0) } }) {
                self.lines.remove(at: i)
                return true
            }
            return nil
        } ?? false
    }

    func discard(_ prefix: String) {
        lock.lock(); defer { lock.unlock() }
        lines.removeAll { $0.hasPrefix(prefix) }
    }

    /// Consume closure events in arrival order, never search past a parent.
    func closed(_ ids: [String]) -> Bool {
        let expected = ids.map { "SPLIT closed " + $0 }
        return poll(3) {
            self.lock.lock(); defer { self.lock.unlock() }
            let actual = self.lines.filter { $0.hasPrefix("SPLIT closed ") }
            guard actual.count >= expected.count else { return nil as Bool? }
            self.lines.removeAll { $0.hasPrefix("SPLIT closed ") }
            return actual == expected
        } ?? false
    }

    /// The process's windows: (number, layer, bounds), front to back.
    func windows() -> [(Int, Int, CGRect)] {
        let info = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
        return info.compactMap { w in
            guard (w[kCGWindowOwnerPID as String] as? Int32) == pid,
                  let n = w[kCGWindowNumber as String] as? Int,
                  let layer = w[kCGWindowLayer as String] as? Int,
                  let b = w[kCGWindowBounds as String] as? [String: Double],
                  let rect = CGRect(dictionaryRepresentation: b as CFDictionary) else { return nil }
            return (n, layer, rect)
        }
    }

    /// The page's window, once `pin`ned.
    private var page: Int?
    private var pageWindows: Set<Int> = []

    /// The page's window: the pinned one, else the frontmost layer 0 one.
    func main() -> (Int, CGRect)? {
        let all = windows()
        let w = page.map { p in all.first { $0.0 == p } } ?? all.first { $0.1 == 0 }
        return w.map { ($0.0, $0.2) }
    }

    /// Take the frontmost window for the page's from now on.
    func pin() { page = main()?.0; pageWindows = Set(windows().map { $0.0 }) }

    /// The other windows: a dropdown's, a tip's - children of the pinned
    /// page's window, so at its level.
    func popups() -> [(Int, Int, CGRect)] { windows().filter { !pageWindows.contains($0.0) } }

    func shot(_ name: String) {
        guard let (n, _) = main() else { return }
        shotWindow(n, name)
    }

    func shotWindow(_ n: Int, _ name: String) {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        p.arguments = ["-x", "-o", "-l\(n)", shots + "/" + name + ".png"]
        do {
            try p.run(); p.waitUntilExit()
            step("screenshot " + name, p.terminationStatus == 0)
        } catch { step("screenshot " + name, false, String(describing: error)) }
    }
}

func poll<T>(_ secs: Double, _ f: () -> T?) -> T? {
    let end = Date().addingTimeInterval(secs)
    while Date() < end {
        if let v = f() { return v }
        usleep(50_000)
    }
    return f()
}

// --- input -----------------------------------------------------------------

let src = CGEventSource(stateID: .privateState)

func mouse(_ t: CGEventType, _ p: CGPoint) {
    CGEvent(mouseEventSource: src, mouseType: t, mouseCursorPosition: p, mouseButton: .left)?
        .post(tap: .cghidEventTap)
}

func click(_ p: CGPoint) {
    mouse(.mouseMoved, p); usleep(60_000)
    mouse(.leftMouseDown, p); usleep(60_000)
    mouse(.leftMouseUp, p); usleep(100_000)
}

func move(_ p: CGPoint) { mouse(.mouseMoved, p); usleep(60_000) }

func key(_ code: CGKeyCode) {
    for down in [true, false] {
        let e = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: down)
        e?.flags = []
        e?.post(tap: .cghidEventTap)
        usleep(60_000)
    }
}

func at(_ w: CGRect, _ p: (Double, Double)) -> CGPoint { CGPoint(x: w.minX + p.0, y: w.minY + p.1) }

// --- accessibility -----------------------------------------------------------

func attr(_ e: AXUIElement, _ a: String) -> AnyObject? {
    var v: AnyObject?
    return AXUIElementCopyAttributeValue(e, a as CFString, &v) == .success ? v : nil
}

func find(_ e: AXUIElement, role: String, title: String, depth: Int = 0) -> AXUIElement? {
    if depth > 12 { return nil }
    let t = (attr(e, kAXTitleAttribute) as? String) ?? (attr(e, kAXDescriptionAttribute) as? String) ?? ""
    if (attr(e, kAXRoleAttribute) as? String) == role && t == title { return e }
    for c in (attr(e, kAXChildrenAttribute) as? [AXUIElement]) ?? [] {
        if let f = find(c, role: role, title: title, depth: depth + 1) { return f }
    }
    return nil
}

func axButton(_ app: App, _ title: String) -> AXUIElement? {
    poll(3) { find(AXUIElementCreateApplication(app.pid), role: kAXButtonRole, title: title) }
}

/// The centre of an element on screen.
func centre(_ e: AXUIElement) -> CGPoint? {
    guard let p = attr(e, kAXPositionAttribute), let s = attr(e, kAXSizeAttribute) else { return nil }
    var pos = CGPoint.zero, size = CGSize.zero
    AXValueGetValue(p as! AXValue, .cgPoint, &pos)
    AXValueGetValue(s as! AXValue, .cgSize, &size)
    return CGPoint(x: pos.x + size.width / 2, y: pos.y + size.height / 2)
}

// --- the steps ---------------------------------------------------------------

func smoke(_ path: String) {
    print("examples/smoke")
    guard let app = try? App(path) else { step("launch", false); return }
    defer { if app.process.isRunning { app.process.terminate() } }
    step("ready", app.line("SMOKE ready", 10))
    guard let (_, w) = poll(5, { app.main() }) else { step("a window", false); return }
    step("a window", true, "\(Int(w.width))x\(Int(w.height))")
    app.pin()
    usleep(500_000)
    app.shot("smoke-start")

    click(at(w, button))
    step("a click reaches the button", app.line("SMOKE click btn"))

    click(at(w, select))
    let open = poll(2) { app.popups().isEmpty ? nil : true } ?? false
    step("the <select> opens its dropdown window", open)
    app.shot("smoke-select")
    key(0x7D) // down
    key(0x24) // return
    step("the keys pick Beta", app.line("SMOKE change b"))
    step("and it closes", poll(2) { app.popups().isEmpty ? true : nil } ?? false)
    click(at(w, select))
    _ = poll(2) { app.popups().isEmpty ? nil : true }
    click(at(w, (400, titleH + 250)))
    step("a click elsewhere closes it", poll(2) { app.popups().isEmpty ? true : nil } ?? false)

    move(at(w, (tip.0 - 4, tip.1)))
    move(at(w, tip))
    let shown = poll(5) { app.popups().isEmpty ? nil : true } ?? false
    step("the tip shows", shown)
    app.shot("smoke-tip")
    CGEvent(scrollWheelEvent2Source: src, units: .line, wheelCount: 1,
            wheel1: -1, wheel2: 0, wheel3: 0)?.post(tap: .cghidEventTap)
    step("wheel hides the tip", poll(1) { app.popups().isEmpty ? true : nil } ?? false)
    step("tip returns without mouse movement", poll(6) { app.popups().isEmpty ? nil : true } ?? false)
    move(at(w, (400, titleH + 250)))

    if let b = axButton(app, "Press") {
        let r = AXUIElementPerformAction(b, kAXPressAction as CFString)
        step("AX: Press is a button, AXPress clicks it", r == .success && app.line("SMOKE click btn"))
    } else {
        step("AX: Press is a button", false, "not found")
    }

    // the size it restores to: as it is now
    let before = app.main()?.1 ?? w
    click(at(before, (before.width - captionW * 1.5, titleH / 2)))
    var big = poll(3) { app.main().flatMap { $0.1.width > before.width + 1 ? $0.1 : nil } }
    // the zoom animates: its last frame
    usleep(1_000_000)
    if big != nil { big = app.main()?.1 }
    step("the page's maximize button zooms", big != nil)
    if let big {
        click(at(big, (big.width - captionW * 1.5, titleH / 2)))
        let back = poll(3) { app.main().flatMap { abs($0.1.width - before.width) < 2 ? true : nil } } ?? false
        step("and again restores", back)
    }

    guard let (_, now) = app.main() else { step("a window to close", false); return }
    click(at(now, (now.width - captionW / 2, titleH / 2)))
    let gone = poll(5) { app.process.isRunning ? nil : true } ?? false
    step("the page's close button ends the app", gone && app.process.terminationStatus == 0)
}

/// The text of an element: its value, or its title.
func text(_ e: AXUIElement) -> String {
    (attr(e, kAXValueAttribute) as? String) ?? (attr(e, kAXTitleAttribute) as? String) ?? ""
}

func findText(_ e: AXUIElement, _ t: String, depth: Int = 0) -> AXUIElement? {
    if depth > 12 { return nil }
    if (attr(e, kAXRoleAttribute) as? String) == kAXStaticTextRole && text(e) == t { return e }
    for c in (attr(e, kAXChildrenAttribute) as? [AXUIElement]) ?? [] {
        if let f = findText(c, t, depth: depth + 1) { return f }
    }
    return nil
}

func titlebar(_ path: String) {
    print("examples/titlebar (titlebar-system)")
    guard let app = try? App(path) else { step("launch", false); return }
    defer { if app.process.isRunning { app.process.terminate() } }
    guard let (_, w) = poll(10, { app.main() }) else { step("a window", false); return }
    usleep(800_000)
    app.shot("titlebar-system")
    // the strip's label lays out beside the traffic lights, not under them
    let label = poll(3) { findText(AXUIElementCreateApplication(app.pid), "rwg - system buttons") }
    var x = -1.0
    if let l = label, let p = attr(l, kAXPositionAttribute) {
        var pos = CGPoint.zero
        AXValueGetValue(p as! AXValue, .cgPoint, &pos)
        x = pos.x - w.minX
    }
    step("the title strip's content clears the traffic lights", x > 60, "x = \(Int(x))")
}

/// An AX element's frame, in screen points from the top left.
func frameOf(_ e: AXUIElement) -> CGRect? {
    guard let p = attr(e, kAXPositionAttribute), let s = attr(e, kAXSizeAttribute) else { return nil }
    var pos = CGPoint.zero, size = CGSize.zero
    AXValueGetValue(p as! AXValue, .cgPoint, &pos)
    AXValueGetValue(s as! AXValue, .cgSize, &size)
    return CGRect(origin: pos, size: size)
}

// a 52pt title strip (ADR-0272): the traffic lights centred in it, its
// label beside them
func tallTitlebar(_ path: String) {
    print("examples/titlebar (titlebar-sidebar)")
    guard let app = try? App(path) else { step("launch", false); return }
    defer { if app.process.isRunning { app.process.terminate() } }
    guard let (_, w) = poll(10, { app.main() }) else { step("a window", false); return }
    usleep(800_000)
    app.shot("titlebar-sidebar")
    let ax = AXUIElementCreateApplication(app.pid)
    let win = (attr(ax, kAXWindowsAttribute) as? [AXUIElement])?.first
    let top = win.flatMap(frameOf) ?? w
    let close = win.flatMap { attr($0, kAXCloseButtonAttribute) }.map { $0 as! AXUIElement }
    let zoom = win.flatMap { attr($0, kAXZoomButtonAttribute) }.map { $0 as! AXUIElement }
    // placed after the first frame: wait for it
    let centre = { close.flatMap(frameOf).map { $0.midY - top.minY } ?? -1 }
    let cy = poll(3) { abs(centre() - 26) <= 1.5 ? centre() : nil } ?? centre()
    step("the traffic lights are centred in the strip", abs(cy - 26) <= 1.5, "y = \(cy)")
    let right = zoom.flatMap(frameOf).map { $0.maxX - top.minX } ?? 1e9
    let label = poll(3) { findText(ax, "rwg - material") }.flatMap(frameOf).map { $0.minX - top.minX } ?? -1
    step("the strip's label is beside them", label > right, "label x = \(Int(label)), buttons end \(Int(right))")
}

func windows(_ path: String) {
    print("examples/windows")
    guard let app = try? App(path) else { step("launch", false); return }
    defer { if app.process.isRunning { app.process.terminate() } }
    step("ready", app.line("WINDOWS ready", 10))
    usleep(500_000)

    guard let new = axButton(app, "New note") else { step("AX: New note", false); return }
    AXUIElementPerformAction(new, kAXPressAction as CFString)
    step("a note opens in a window of its own", app.line("WINDOWS note opened 1")
        && poll(3) { app.windows().filter { $0.1 == 0 }.count >= 2 ? true : nil } == true)

    guard let settings = axButton(app, "Settings...") else { step("AX: Settings", false); return }
    AXUIElementPerformAction(settings, kAXPressAction as CFString)
    step("Settings opens", app.line("WINDOWS settings opened"))
    usleep(500_000)
    app.shot("windows-modal")
    if let p = centre(new) {
        click(p)
        step("the modal window blocks its owner", !app.line("WINDOWS note opened", 1.5))
    }
    // a real click: the window closes from inside its own mouseUp
    if let close = axButton(app, "Close"), let p = centre(close) {
        click(p)
        step("Close ends the modal window", app.line("WINDOWS settings closed"))
        usleep(500_000)
        step("and only it", app.process.isRunning && app.main() != nil)
    } else {
        step("AX: Close", false)
    }
    // found again: the tree changed since
    usleep(300_000)
    if let again = axButton(app, "New note") {
        AXUIElementPerformAction(again, kAXPressAction as CFString)
    }
    step("and the owner takes input again", app.line("WINDOWS note opened 2"))
}

/// A dialog in a window of its own (ADR-0254): its window has the dialog's
/// tree, with the focus in it, and an action there runs on the page.
func dialog(_ path: String) {
    print("examples/dialog")
    guard let app = try? App(path) else { step("launch", false); return }
    defer { if app.process.isRunning { app.process.terminate() } }
    guard poll(10, { app.main() }) != nil else { step("a window", false); return }
    usleep(800_000)
    guard let open = axButton(app, "Export\u{2026}") else { step("AX: Export...", false); return }
    AXUIElementPerformAction(open, kAXPressAction as CFString)
    let windowOf = { (e: AXUIElement) -> String in
        attr(e, kAXWindowAttribute).flatMap { attr($0 as! AXUIElement, kAXTitleAttribute) as? String } ?? ""
    }
    let cancel = poll(3) { () -> AXUIElement? in
        guard let c = find(AXUIElementCreateApplication(app.pid), role: kAXButtonRole, title: "Cancel") else { return nil }
        return windowOf(c) == "Export report" ? c : nil
    }
    step("the dialog's window has its tree", cancel != nil)
    let focus = poll(2) { () -> String? in
        guard let f = attr(AXUIElementCreateApplication(app.pid), kAXFocusedUIElementAttribute) else { return nil }
        let e = f as! AXUIElement
        let t = "\((attr(e, kAXTitleAttribute) as? String) ?? "") in \(windowOf(e))"
        return t == "Export in Export report" ? t : nil
    }
    step("the focus is in it", focus != nil, focus ?? "")
    guard let c = cancel else { return }
    AXUIElementPerformAction(c, kAXPressAction as CFString)
    step("AX: Cancel in it closes it", poll(3) { app.windows().count == 1 ? true : nil } ?? false)
}

func byID(_ app: App, _ id: String) -> AXUIElement? {
    func walk(_ e: AXUIElement, _ depth: Int = 0) -> AXUIElement? {
        if depth > 16 { return nil }
        if attr(e, "AXIdentifier") as? String == id { return e }
        for c in (attr(e, kAXChildrenAttribute) as? [AXUIElement]) ?? [] {
            if let found = walk(c, depth + 1) { return found }
        }
        return nil
    }
    return poll(3) { walk(AXUIElementCreateApplication(app.pid)) }
}

func focusedID(_ app: App) -> String {
    guard let e = attr(AXUIElementCreateApplication(app.pid), kAXFocusedUIElementAttribute) else { return "" }
    return attr(e as! AXUIElement, "AXIdentifier") as? String ?? ""
}

func frontmostPID() -> pid_t {
    guard let e = attr(AXUIElementCreateSystemWide(), kAXFocusedApplicationAttribute) else { return -1 }
    var pid: pid_t = -1
    AXUIElementGetPid(e as! AXUIElement, &pid)
    return pid
}

func chord(_ code: CGKeyCode, _ flags: CGEventFlags) {
    for down in [true, false] {
        let e = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: down)
        e?.flags = flags; e?.post(tap: .cghidEventTap); usleep(80_000)
    }
}

func typeText(_ s: String) {
    let units = Array(s.utf16)
    for down in [true, false] {
        let event = CGEvent(keyboardEventSource: src, virtualKey: 0, keyDown: down)
        event?.flags = []
        units.withUnsafeBufferPointer { event?.keyboardSetUnicodeString(stringLength: units.count, unicodeString: $0.baseAddress) }
        event?.post(tap: .cghidEventTap); usleep(100_000)
    }
}

/// SplitButton chains through native AppKit windows, real keys and AX.
func split(_ path: String, _ appearance: String, _ otherPath: String) {
    print("examples/split-button (" + appearance + ")")
    guard let app = try? App(path, appearance: appearance) else { step("launch split", false); return }
    defer { if app.process.isRunning { app.process.terminate() } }
    guard poll(10, { app.main() }) != nil else { step("split window", false); return }
    guard byID(app, "settings") != nil else { step("split controls", false); return }
    app.pin()
    let previousSource = TISCopyCurrentKeyboardInputSource().takeRetainedValue()
    defer { TISSelectInputSource(previousSource) }
    let sources = TISCreateInputSourceList([kTISPropertyInputSourceID as String: "com.apple.keylayout.ABC"] as CFDictionary, false).takeRetainedValue() as! [TISInputSource]
    let abc = sources.first.map { TISSelectInputSource($0) == noErr } ?? false
    step("ABC input source for native dead key", abc)
    let ax = AXUIElementCreateApplication(app.pid)
    func count(_ n: Int) -> Bool { poll(3) { app.popups().count == n ? true : nil } ?? false }
    func open(_ id: String, _ root: String) -> Bool {
        guard let e = byID(app, id), let r = frameOf(e) else { step("AX opener " + id, false); return false }
        if id == "format" { click(CGPoint(x: r.maxX - 5, y: r.midY)) }
        else { AXUIElementPerformAction(e, "AXShowMenu" as CFString) }
        let ok = app.line("SPLIT opened " + root)
        step("open " + root, ok)
        return ok
    }
    func focus(_ id: String) -> Bool { poll(2) { focusedID(app) == id ? true : nil } ?? false }
    if let save = byID(app, "save") {
        step("SplitButton native role", attr(save, kAXRoleAttribute) as? String == "AXMenuButton")
        step("AXPress primary action", AXUIElementPerformAction(save, kAXPressAction as CFString) == .success && app.line("SPLIT primary save"))
        step("AXShowMenu opens separately", AXUIElementPerformAction(save, "AXShowMenu" as CFString) == .success && app.line("SPLIT opened save-menu"))
        key(0x35)
        step("AX-opened menu closes", count(0))
    }
    if let disabled = byID(app, "disabled") {
        step("disabled split retains role and state", attr(disabled, kAXRoleAttribute) as? String == "AXMenuButton" && attr(disabled, kAXEnabledAttribute) as? Bool == false)
    }
    guard open("settings", "settings-popup") else { return }
    step("editor autofocus", focus("name"))
    chord(0x00, .maskCommand); typeText("Edited on Mac")
    step("native text reaches editor", byID(app, "name").flatMap { attr($0, kAXValueAttribute) as? String } == "Edited on Mac")
    guard open("format", "format") else { return }
    step("select preserves parent", count(2))
    if let picker = app.popups().min(by: { $0.2.height < $1.2.height }),
       let windows = attr(ax, kAXWindowsAttribute) as? [AXUIElement],
       let win = windows.first(where: { frameOf($0).map { abs($0.minY - picker.2.minY) < 2 && abs($0.height - picker.2.height) < 2 } ?? false }),
       let row = findText(win, "Plain text").flatMap(frameOf),
       let anchor = byID(app, "format").flatMap(frameOf) {
        step("selected grouped row is centered on select", abs(row.midY - anchor.midY) <= 2, "dy = \(row.midY - anchor.midY)")
    } else { step("selected grouped row geometry", false) }
    let group = find(ax, role: kAXGroupRole, title: "Text formats")
    step("AX named optgroup", group != nil)
    let unavailable = find(ax, role: kAXGroupRole, title: "Unavailable formats")
    let pdf = unavailable.flatMap { (attr($0, kAXChildrenAttribute) as? [AXUIElement])?.first }
    step("disabled group and its option", unavailable.flatMap { attr($0, kAXEnabledAttribute) as? Bool } == false && pdf.flatMap { attr($0, kAXEnabledAttribute) as? Bool } == false)
    for (i, item) in app.popups().sorted(by: { $0.2.height < $1.2.height }).enumerated() {
        app.shotWindow(item.0, "split-" + appearance + "-group-\(i)")
    }
    key(0x7D); key(0x24)
    step("caption selects independent value", app.line("SPLIT format markdown") && count(1))
    guard open("format", "format") else { return }
    key(0x7D); key(0x24)
    step("navigation skips disabled group", !app.line("SPLIT format pdf", 0.2) && count(1))
    guard open("advanced", "advanced-popup") else { return }
    step("child editor autofocus and parent survives", count(2) && focus("advanced-text"))
    if abc {
        chord(0x00, .maskCommand)
        chord(0x0E, .maskAlternate); key(0x0E) // ABC Option+E, E -> e acute
        step("native dead key commits in child popup", poll(2) { byID(app, "advanced-text").flatMap { attr($0, kAXValueAttribute) as? String } == "\u{e9}" ? true : nil } ?? false)
    }
    chord(0x00, .maskCommand); typeText("Child text")
    key(0x35)
    step("Escape restores child opener", app.line("SPLIT closed advanced-popup") && count(1) && focus("advanced"))
    guard open("advanced", "advanced-popup") else { return }
    step("child editor persists", byID(app, "advanced-text").flatMap { attr($0, kAXValueAttribute) as? String } == "Child text")
    if let r = byID(app, "name").flatMap(frameOf) { click(CGPoint(x: r.minX + 5, y: r.midY)) }
    step("ancestor press closes child only", app.line("SPLIT closed advanced-popup") && count(1))
    // The dismissing press is consumed; a second press opens a sibling.
    guard open("advanced", "advanced-popup") else { return }
    if let r = byID(app, "review").flatMap(frameOf) { click(CGPoint(x: r.maxX - 5, y: r.midY)) }
    step("sibling press dismisses old branch", app.line("SPLIT closed advanced-popup") && count(1))
    guard open("review", "review-popup") else { return }
    step("sibling opens under surviving parent", count(2))
    key(0x35)
    step("sibling Escape restores opener", app.line("SPLIT closed review-popup") && focus("review"))
    guard open("advanced", "advanced-popup") else { return }
    app.discard("SPLIT closed ")
    if let (_, w) = app.main() { click(at(w, (w.width - 20, w.height - 20))) }
    step("outside closes child before parent", count(0) && app.closed(["advanced-popup", "settings-popup"]) && focus("settings"))

    // Reopening immediately exercises late resign-key / closed callbacks.
    for _ in 0..<3 {
        guard open("settings", "settings-popup"), open("advanced", "advanced-popup") else { return }
        key(0x35); key(0x35)
        step("rapid reopen retains valid instances", count(0) && app.process.isRunning)
    }
    for action in ["move", "resize"] {
        guard open("settings", "settings-popup"), open("advanced", "advanced-popup") else { return }
        app.discard("SPLIT closed ")
        if let win = (attr(ax, kAXWindowsAttribute) as? [AXUIElement])?.first(where: { attr($0, kAXTitleAttribute) as? String == "rwg - SplitButton" }),
           let r = frameOf(win) {
            if action == "move" {
                var p = CGPoint(x: r.minX + 25, y: r.minY + 15)
                let v = AXValueCreate(.cgPoint, &p)!
                step("AX owner move", AXUIElementSetAttributeValue(win, kAXPositionAttribute as CFString, v) == .success)
            } else {
                var size = CGSize(width: r.width + 35, height: r.height + 20)
                let v = AXValueCreate(.cgSize, &size)!
                step("AX owner resize", AXUIElementSetAttributeValue(win, kAXSizeAttribute as CFString, v) == .success)
            }
        } else { step("AX owner for " + action, false) }
        step(action + " cascades child before parent", count(0) && app.closed(["advanced-popup", "settings-popup"]))
    }
    guard open("settings", "settings-popup"), open("advanced", "advanced-popup") else { return }
    app.discard("SPLIT closed ")
    // A separate document in the same process takes the key without input
    // passing through an outside-press monitor.
    if let other = (attr(ax, kAXWindowsAttribute) as? [AXUIElement])?.first(where: { attr($0, kAXTitleAttribute) as? String == "Popup focus target" }) {
        AXUIElementPerformAction(other, kAXRaiseAction as CFString)
        AXUIElementSetAttributeValue(other, kAXMainAttribute as CFString, kCFBooleanTrue)
        step("other document dismisses chain", count(0) && app.closed(["advanced-popup", "settings-popup"]))
        step("closure does not steal document focus", poll(2) { focusedID(app) == "other" ? true : nil } ?? false, focusedID(app))
    } else { step("second document", false) }
    guard open("settings", "settings-popup"), open("advanced", "advanced-popup") else { return }
    app.discard("SPLIT closed ")
    if let other = try? App(otherPath, appearance: appearance) {
        defer { if other.process.isRunning { other.process.terminate() } }
        step("external app deactivates chain", poll(5) { frontmostPID() == other.pid ? true : nil } ?? false, "focused pid \(frontmostPID()), expected \(other.pid)")
        step("deactivation closes child before parent", count(0) && app.closed(["advanced-popup", "settings-popup"]))
        usleep(200_000)
        step("closure does not reactivate app", frontmostPID() == other.pid)
    } else { step("deactivation app launch", false) }
}

func calculator(_ path: String, _ appearance: String) {
    print("examples/calculator (" + appearance + ")")
    guard let app = try? App(path, appearance: appearance) else { step("launch calculator", false); return }
    defer { if app.process.isRunning { app.process.terminate() } }
    guard poll(10, { app.main() }) != nil else { step("calculator window", false); return }
    app.pin()
    guard let input = byID(app, "expr"), let p = centre(input) else { step("calculator input", false); return }
    click(p); chord(0x00, .maskCommand); typeText("6*7"); key(0x24)
    app.shot("calculator-" + appearance + "-result")
    chord(0x08, .maskCommand)
    step("Cmd+C copies evaluated result", poll(3) { NSPasteboard.general.string(forType: .string) == "42" ? true : nil } ?? false)
    key(0x35); typeText("sin(x)"); key(0x24)
    if let (_, w) = app.main() { move(at(w, (w.width * 0.74, w.height * 0.45))) }
    usleep(500_000)
    app.shot("calculator-" + appearance + "-trace")
    step("calculator remains running", app.process.isRunning)
    chord(0x0D, .maskCommand) // Cmd+W remains the native Close equivalent.
    step("native Cmd+W still closes", poll(3) { app.process.isRunning ? nil : true } ?? false)
}

// Only press Cancel inside this example's accessibility tree. The result
// also verifies that JS promises and Rust callbacks survive the modal loop.
func systemDialogs(_ path: String) {
    for (mode, expected) in [("js-open", "js result null"),
                             ("rust-save-async", "rust result Ok(None)"),
                             ("js-folder-async-multiple", "js result null")] {
        guard let app = try? App(path, arguments: [mode, "-AppleLanguages", "(en)"]) else {
            step("launch " + mode, false); continue
        }
        defer { if app.process.isRunning { app.process.terminate() } }
        guard let cancel = axButton(app, "Cancel") else {
            step("native panel " + mode, false); continue
        }
        _ = AXUIElementPerformAction(cancel, kAXPressAction as CFString)
        step("cancel " + mode, app.line("DIALOG " + expected))
    }
}

func drag(_ start: CGPoint, _ end: CGPoint) {
    move(start)
    mouse(.leftMouseDown, start)
    usleep(100_000)
    // Let AppKit take over the gesture before crossing the target. On a
    // cold start it can coalesce the entire path into the initiating event.
    mouse(.leftMouseDragged, CGPoint(x: start.x + 6, y: start.y))
    usleep(350_000)
    for i in 1...12 {
        let t = Double(i) / 12
        mouse(.leftMouseDragged, CGPoint(x: start.x + t * (end.x - start.x),
                                         y: start.y + t * (end.y - start.y)))
        usleep(45_000)
    }
}

func dragDrop(_ path: String, _ nativePath: String) {
    print("examples/drag-drop")
    guard let app = try? App(path) else { step("launch drag-drop", false); return }
    defer { if app.process.isRunning { app.process.terminate() } }
    guard let (_, w) = poll(8, { app.main() }) else { step("drag window", false); return }
    app.pin()
    usleep(400_000)
    // Activate on blank page space before the first drag.
    click(at(w, (330, 320)))
    app.shot("drag-start")
    let start = at(w, (100, 320))
    let end = at(w, (130, 195))
    for cancel in [true, false] {
        drag(start, end)
        // Keep moving inside the target until the native session reports
        // entry, including when AppKit coalesces the first drag events.
        var preview = false
        for i in 0..<12 {
            if app.line("DROP preview", 0.2) { preview = true; break }
            mouse(.leftMouseDragged, CGPoint(x: end.x + CGFloat(i % 2), y: end.y))
        }
        if cancel { key(0x35) }
        mouse(.leftMouseUp, end)
        step("note preview", preview)
        if cancel {
            step("Esc cancels the note", app.line("LOCAL result none", 2))
            step("no drop on cancel", !app.line("LOCAL accepted", 0.2))
        } else {
            step("same-window drop", app.line("LOCAL accepted A note copied inside rwg", 2))
            step("source receives Copy", app.line("LOCAL result copy", 2))
        }
        usleep(300_000)
    }
    let fixtures = [shots + "/drag-start.png", shots]
    guard let native = try? App(nativePath, arguments: fixtures) else {
        step("launch native drag", false); return
    }
    defer { if native.process.isRunning { native.process.terminate() } }
    guard let pair = poll(5, { () -> [CGRect]? in
        let windows = native.windows().filter { $0.1 == 0 }.map { $0.2 }.sorted { $0.minY < $1.minY }
        return windows.count == 2 ? windows : nil
    }) else { step("native source and receiver", false); return }
    usleep(400_000)
    let card = at(pair[0], (100, 78))
    let inbox = at(pair[1], (100, 78))
    drag(card, inbox)
    mouse(.leftMouseUp, inbox)
    step("typed note across windows", native.line("NATIVE received Local note", 3))
    step("native local Copy", native.line("NATIVE result Copy", 3))
    usleep(300_000)
    drag(card, end)
    mouse(.leftMouseUp, end)
    step("native file list across processes", app.line("DROP accepted [", 3, containing: fixtures + ["\"kind\":\"file\"", "\"kind\":\"folder\""]))
    step("external Copy", native.line("NATIVE result Copy", 3))
}

print("trusted for accessibility:", AXIsProcessTrusted())
guard AXIsProcessTrusted() else {
    print("gui-smoke: grant Accessibility to the terminal/editor, then rerun")
    exit(1)
}
smoke(CommandLine.arguments[1])
dragDrop(CommandLine.arguments[10], CommandLine.arguments[11])
windows(CommandLine.arguments[2])
titlebar(CommandLine.arguments[4])
dialog(CommandLine.arguments[5])
tallTitlebar(CommandLine.arguments[6])
for appearance in ["Light", "Dark"] {
    split(CommandLine.arguments[7], appearance, CommandLine.arguments[8])
    calculator(CommandLine.arguments[8], appearance)
}
systemDialogs(CommandLine.arguments[9])
print(failures == 0 ? "\ngui-smoke: all steps passed" : "\ngui-smoke: \(failures) step(s) FAILED")
print("screenshots: " + shots)
exit(failures == 0 ? 0 : 1)
