import AppKit
import ApplicationServices

// Like the embedded driver, this direct child inherits the desktop app's TCC identity.
if let mode = CommandLine.arguments.dropFirst().first {
    guard mode == "--status" || mode == "--grant" else { exit(1) }
    if mode == "--grant" {
        let pane: String?
        if !AXIsProcessTrusted() {
            let prompt = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
            _ = AXIsProcessTrustedWithOptions([prompt: true] as CFDictionary)
            pane = "Accessibility"
        } else if !CGPreflightScreenCaptureAccess() {
            pane = CGRequestScreenCaptureAccess() ? nil : "ScreenCapture"
        } else {
            pane = nil
        }
        if let pane, let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_\(pane)") {
            NSWorkspace.shared.open(url)
        }
    }
    print(AXIsProcessTrusted(), CGPreflightScreenCaptureAccess())
    exit(0)
}

struct Request: Decodable {
    let pid: Int32?
    let bundle: String?
    let thread: String
    let allowed: Set<String>
}

let request = try JSONDecoder().decode(Request.self, from: FileHandle.standardInput.readDataToEndOfFile())
let workspace = NSWorkspace.shared
let preferences = UserDefaults(suiteName: "local.aicoding.rune")!
let approvals = "AICodingApprovedApps"

func target() -> URL? {
    if let pid = request.pid {
        return NSRunningApplication(processIdentifier: pid)?.bundleURL?.resolvingSymlinksInPath()
    }
    guard let bundle = request.bundle else { return nil }
    return workspace.urlForApplication(withBundleIdentifier: bundle)?.resolvingSymlinksInPath()
}

guard let url = target(), let id = Bundle(url: url)?.bundleIdentifier,
      request.bundle == nil || request.bundle == id else { exit(1) }

let identity = "\(id):\(url.path)"
var saved = Set(preferences.stringArray(forKey: approvals) ?? [])
if !request.allowed.contains(identity) && !saved.contains(identity) {
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    let alert = NSAlert()
    alert.messageText = "Allow AI Coding to view and control \(url.deletingPathExtension().lastPathComponent)?"
    alert.informativeText = "\(url.path)\n\nThread: \(request.thread)\nAllow applies to this thread’s current session. Always Allow applies across sessions and threads."
    alert.icon = workspace.icon(forFile: url.path)
    alert.addButton(withTitle: "Deny")
    alert.addButton(withTitle: "Allow")
    alert.addButton(withTitle: "Always Allow")
    app.activate(ignoringOtherApps: true)
    let choice = alert.runModal()
    guard choice == .alertSecondButtonReturn || choice == .alertThirdButtonReturn,
          target() == url else { exit(1) }
    if choice == .alertThirdButtonReturn {
        saved = Set(preferences.stringArray(forKey: approvals) ?? [])
        saved.insert(identity)
        preferences.set(Array(saved), forKey: approvals)
    }
}
FileHandle.standardOutput.write(try JSONEncoder().encode(identity))
